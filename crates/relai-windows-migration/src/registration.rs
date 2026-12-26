//! The narrowly owned stock NSIS registration and its native replacement.
//! Opens only that product's existing keys; never invokes an uninstaller.
use crate::{
    Inventory, StockInventory, StockVersion,
    activate::{ActivationError, DEFAULT_FOLDER, activate_staged, reopen_verified_desktop},
    retirement::{RetirementError, retire_verified_stock},
};
use std::{
    ffi::{OsStr, OsString},
    io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
    System::{
        Com::CoTaskMemFree,
        Registry::{
            HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE,
            KEY_WOW64_32KEY, KEY_WOW64_64KEY, REG_SZ, RegCloseKey, RegDeleteValueW, RegOpenKeyExW,
            RegQueryValueExW, RegSetValueExW,
        },
    },
    UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath},
};

const COMPAT: &str = r"Software\ec2789f2-8b77-5e50-ae3c-6c12a7aa6ecb";
const UNINSTALL: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\ec2789f2-8b77-5e50-ae3c-6c12a7aa6ecb";

#[derive(Debug)]
pub enum RegistrationError {
    UnexpectedRegistration,
    RegistryAccess(io::Error),
    Activation(ActivationError),
    RestoreWasIncomplete,
}
fn os_error(code: u32) -> RegistrationError {
    RegistrationError::RegistryAccess(io::Error::from_raw_os_error(code as i32))
}
fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Value {
    kind: u32,
    bytes: Vec<u8>,
}
impl Value {
    fn string(s: &OsStr) -> Self {
        Self {
            kind: REG_SZ,
            bytes: wide(s).into_iter().flat_map(u16::to_le_bytes).collect(),
        }
    }
    fn as_os(&self) -> Option<OsString> {
        if self.kind != REG_SZ || self.bytes.len() < 2 || self.bytes.len() % 2 != 0 {
            return None;
        }
        let mut units: Vec<u16> = self
            .bytes
            .chunks_exact(2)
            .map(|v| u16::from_le_bytes([v[0], v[1]]))
            .collect();
        if units.pop() != Some(0) || units.contains(&0) {
            return None;
        }
        Some(OsString::from_wide(&units))
    }
}
impl Key {
    fn open(hive: HKEY, subkey: &str, access: u32) -> Result<Option<Self>, RegistrationError> {
        let subkey = wide(OsStr::new(subkey));
        let mut key = null_mut();
        let code = unsafe { RegOpenKeyExW(hive, subkey.as_ptr(), 0, access, &mut key) };
        match code {
            ERROR_SUCCESS if !key.is_null() => Ok(Some(Self(key))),
            ERROR_FILE_NOT_FOUND => Ok(None),
            code => Err(os_error(code)),
        }
    }
    fn read(&self, name: &str) -> Result<Option<Value>, RegistrationError> {
        let name = wide(OsStr::new(name));
        let mut buf = vec![0; 8192];
        let mut size = buf.len() as u32;
        let mut kind = 0;
        let code = unsafe {
            RegQueryValueExW(
                self.0,
                name.as_ptr(),
                null(),
                &mut kind,
                buf.as_mut_ptr(),
                &mut size,
            )
        };
        match code {
            ERROR_SUCCESS if size as usize <= buf.len() => {
                buf.truncate(size as usize);
                Ok(Some(Value { kind, bytes: buf }))
            }
            ERROR_FILE_NOT_FOUND => Ok(None),
            code => Err(os_error(code)),
        }
    }
    fn write(&self, name: &str, value: Option<&Value>) -> Result<(), RegistrationError> {
        let name = wide(OsStr::new(name));
        let code = if let Some(v) = value {
            unsafe {
                RegSetValueExW(
                    self.0,
                    name.as_ptr(),
                    0,
                    v.kind,
                    v.bytes.as_ptr(),
                    v.bytes.len() as u32,
                )
            }
        } else {
            let code = unsafe { RegDeleteValueW(self.0, name.as_ptr()) };
            if code == ERROR_FILE_NOT_FOUND {
                return Ok(());
            }
            code
        };
        if code == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(os_error(code))
        }
    }
    fn require_string(&self, name: &str, value: &OsStr) -> Result<(), RegistrationError> {
        let actual = self
            .read(name)?
            .and_then(|v| v.as_os())
            .ok_or(RegistrationError::UnexpectedRegistration)?;
        if actual == value {
            Ok(())
        } else {
            Err(RegistrationError::UnexpectedRegistration)
        }
    }
}

pub fn known_programs_folder() -> Result<PathBuf, RegistrationError> {
    let mut path = null_mut();
    let code = unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, 0, null_mut(), &mut path) };
    let result = if code < 0 || path.is_null() {
        Err(RegistrationError::UnexpectedRegistration)
    } else {
        let mut len = 0;
        while len < 32768 && unsafe { *path.add(len) } != 0 {
            len += 1;
        }
        if len == 0 || len == 32768 {
            Err(RegistrationError::UnexpectedRegistration)
        } else {
            let directory = OsString::from_wide(unsafe { std::slice::from_raw_parts(path, len) });
            Ok(PathBuf::from(directory).join("Programs"))
        }
    };
    if !path.is_null() {
        unsafe { CoTaskMemFree(path.cast()) };
    }
    result
}

fn command(path: &Path, suffix: &str) -> OsString {
    let mut cmd = OsString::from("\"");
    cmd.push(path.as_os_str());
    cmd.push("\"");
    cmd.push(suffix);
    cmd
}
fn require_no_machine_registration() -> Result<(), RegistrationError> {
    for view in [KEY_WOW64_32KEY, KEY_WOW64_64KEY] {
        for subkey in [COMPAT, UNINSTALL] {
            if Key::open(HKEY_LOCAL_MACHINE, subkey, KEY_QUERY_VALUE | view)?.is_some() {
                return Err(RegistrationError::UnexpectedRegistration);
            }
        }
    }
    Ok(())
}

fn open_compat(install: &Path, view: u32) -> Result<(), RegistrationError> {
    let key = Key::open(HKEY_CURRENT_USER, COMPAT, KEY_QUERY_VALUE | view)?
        .ok_or(RegistrationError::UnexpectedRegistration)?;
    key.require_string("InstallLocation", install.as_os_str())?;
    key.require_string("ShortcutName", OsStr::new(DEFAULT_FOLDER))
}

fn open_stock_view(
    install: &Path,
    stock: StockVersion,
    view: u32,
    access: u32,
) -> Result<Key, RegistrationError> {
    open_compat(install, view)?;
    let key = Key::open(HKEY_CURRENT_USER, UNINSTALL, access | view)?
        .ok_or(RegistrationError::UnexpectedRegistration)?;
    let expected_version = stock.version_text();
    let uninstaller = install.join("Uninstall Rel.AI MCP.exe");
    key.require_string("DisplayVersion", OsStr::new(expected_version))?;
    key.require_string(
        "DisplayName",
        OsStr::new(&format!("Rel.AI MCP {expected_version}")),
    )?;
    key.require_string("UninstallString", &command(&uninstaller, " /currentuser"))?;
    if stock == StockVersion::V1_3_0 {
        // Observed metadata only. Neither form is invoked during migration.
        key.require_string(
            "QuietUninstallString",
            &command(&uninstaller, " /currentuser /S"),
        )?;
        if key.read("InstallLocation")?.is_some() {
            return Err(RegistrationError::UnexpectedRegistration);
        }
    }
    Ok(key)
}

fn open_stock(programs: &Path, stock: StockVersion, access: u32) -> Result<Key, RegistrationError> {
    require_no_machine_registration()?;
    let install = programs.join(DEFAULT_FOLDER);
    if stock == StockVersion::V1_3_0 {
        open_stock_view(&install, stock, KEY_WOW64_32KEY, KEY_QUERY_VALUE)?;
    }
    open_stock_view(&install, stock, KEY_WOW64_64KEY, access)
}

/// Read only the ordinary native per-user NSIS registration. Unlike stock,
/// both native variants name the exact installed uninstaller without arguments
/// in UninstallString. A migrated registration alone has a quiet /S entry.
pub fn check_native_release_installation(version: &str) -> Result<PathBuf, RegistrationError> {
    require_no_machine_registration()?;
    let install = known_programs_folder()?.join(DEFAULT_FOLDER);
    let uninstaller = install.join("Uninstall Rel.AI MCP.exe");
    let mut icon = install.join("Rel.AI MCP.exe").into_os_string();
    icon.push(",0");
    let view = KEY_WOW64_64KEY;
    open_compat(&install, view)?;
    let key = Key::open(HKEY_CURRENT_USER, UNINSTALL, KEY_QUERY_VALUE | view)?
        .ok_or(RegistrationError::UnexpectedRegistration)?;
    key.require_string("DisplayName", OsStr::new(DEFAULT_FOLDER))?;
    key.require_string("DisplayVersion", OsStr::new(version))?;
    key.require_string("InstallLocation", install.as_os_str())?;
    key.require_string("DisplayIcon", &icon)?;
    key.require_string("UninstallString", &command(&uninstaller, ""))?;
    if let Some(quiet) = key.read("QuietUninstallString")? {
        if quiet.as_os() != Some(command(&uninstaller, " /S")) {
            return Err(RegistrationError::UnexpectedRegistration);
        }
    }
    Ok(install)
}

pub fn check_current_user(stock: &StockInventory) -> Result<PathBuf, RegistrationError> {
    let programs = known_programs_folder()?;
    open_stock(&programs, stock.version(), KEY_QUERY_VALUE)?;
    Ok(programs)
}

/// Called only once a complete native payload has been staged. The native
/// inventory must be authenticated by the installer that supplies it.
#[derive(Debug)]
pub enum PublishedMigration {
    StockRemoved,
    // Activation is committed. Never move the old install back after cleanup
    // might have removed part of it.
    StockCleanupIncomplete(RetirementError),
    RegistrationChangedBeforeCleanup,
    NativeReopenFailed(ActivationError),
}

pub fn publish_staged_and_retire(
    stock: &StockInventory,
    native: &Inventory,
    version: &str,
    reopen: bool,
) -> Result<PublishedMigration, RegistrationError> {
    if !stock.version().allows_target(version) {
        return Err(RegistrationError::UnexpectedRegistration);
    }
    let programs = known_programs_folder()?;
    let key = open_stock(&programs, stock.version(), KEY_QUERY_VALUE | KEY_SET_VALUE)?;
    let install = programs.join(DEFAULT_FOLDER);
    let uninstaller = install.join("Uninstall Rel.AI MCP.exe");
    let mut icon = install.join("Rel.AI MCP.exe").into_os_string();
    icon.push(",0");
    let fields = [
        ("DisplayName", Value::string(OsStr::new(DEFAULT_FOLDER))),
        ("DisplayVersion", Value::string(OsStr::new(version))),
        ("InstallLocation", Value::string(install.as_os_str())),
        ("DisplayIcon", Value::string(&icon)),
        ("UninstallString", Value::string(&command(&uninstaller, ""))),
        (
            "QuietUninstallString",
            Value::string(&command(&uninstaller, " /S")),
        ),
    ];
    let before = fields
        .iter()
        .map(|(name, _)| key.read(name))
        .collect::<Result<Vec<_>, _>>()?;
    let mut restore_failed = false;
    let check_latest_stock = || {
        if stock.version() == StockVersion::V1_3_0 {
            open_stock(&programs, stock.version(), KEY_QUERY_VALUE).map_err(|_| ())?;
        }
        Ok(())
    };
    let result = activate_staged(
        &programs,
        stock.ownership(),
        native,
        check_latest_stock,
        || {
            // A concurrent operation that appeared during the swap is not ours.
            check_latest_stock()?;
            // A concurrent operation that changed this record is not ours to overwrite.
            for ((name, _), original) in fields.iter().zip(&before) {
                if key.read(name).map_err(|_| ())?.as_ref() != original.as_ref() {
                    return Err(());
                }
            }
            for (i, (name, value)) in fields.iter().enumerate() {
                if key.write(name, Some(value)).is_err() {
                    for j in (0..i).rev() {
                        if key.write(fields[j].0, before[j].as_ref()).is_err() {
                            restore_failed = true;
                        }
                    }
                    return Err(());
                }
            }
            Ok(())
        },
    );
    if restore_failed {
        return Err(RegistrationError::RestoreWasIncomplete);
    }
    result.map_err(RegistrationError::Activation)?;

    // Reuse the exact registration check before retirement and any reopen.
    let registration_is_current = || {
        if !fields
            .iter()
            .all(|(name, value)| matches!(key.read(name), Ok(Some(current)) if &current == value))
        {
            return false;
        }
        stock.version() != StockVersion::V1_3_0
            || (require_no_machine_registration().is_ok()
                && [KEY_WOW64_32KEY, KEY_WOW64_64KEY].into_iter().all(|view| {
                    open_compat(&install, view).is_ok()
                        && matches!(Key::open(HKEY_CURRENT_USER, UNINSTALL, KEY_QUERY_VALUE | view),
                            Ok(Some(key)) if fields.iter().all(|(name, value)|
                                matches!(key.read(name), Ok(Some(current)) if &current == value)))
                }))
    };
    if !registration_is_current() {
        return Ok(PublishedMigration::RegistrationChangedBeforeCleanup);
    }
    if let Err(error) = retire_verified_stock(&programs, stock.ownership(), native) {
        return Ok(PublishedMigration::StockCleanupIncomplete(error));
    }
    if reopen {
        if !registration_is_current() {
            return Ok(PublishedMigration::NativeReopenFailed(
                io::Error::other("native registration could not be confirmed before reopen").into(),
            ));
        }
        if let Err(error) = reopen_verified_desktop(&programs, native) {
            return Ok(PublishedMigration::NativeReopenFailed(error));
        }
    }
    Ok(PublishedMigration::StockRemoved)
}

// Fixture-only fresh-native admission. Stock's argument-suffixed uninstall
// registration is deliberately a different contract.
#[cfg(feature = "native-predecessor-fixture")]
fn open_fresh_native(
    programs: &Path, version: &str, access: u32,
) -> Result<Key, RegistrationError> {
    use windows_sys::Win32::System::Registry::REG_DWORD;
    require_no_machine_registration()?;
    let install = programs.join(DEFAULT_FOLDER);
    let uninstaller = install.join("Uninstall Rel.AI MCP.exe");
    let mut icon = install.join("Rel.AI MCP.exe").into_os_string();
    icon.push(",0");
    let open_view = |view, rights| -> Result<Key, RegistrationError> {
        open_compat(&install, view)?;
        let key = Key::open(HKEY_CURRENT_USER, UNINSTALL, rights | view)?
            .ok_or(RegistrationError::UnexpectedRegistration)?;
        key.require_string("DisplayName", OsStr::new(DEFAULT_FOLDER))?;
        key.require_string("DisplayVersion", OsStr::new(version))?;
        key.require_string("InstallLocation", install.as_os_str())?;
        key.require_string("UninstallString", &command(&uninstaller, ""))?;
        key.require_string("DisplayIcon", &icon)?;
        if key.read("QuietUninstallString")?.is_some() {
            return Err(RegistrationError::UnexpectedRegistration);
        }
        for field in ["NoModify", "NoRepair"] {
            if !matches!(key.read(field)?, Some(v) if v.kind == REG_DWORD && v.bytes == 1_u32.to_le_bytes()) {
                return Err(RegistrationError::UnexpectedRegistration);
            }
        }
        Ok(key)
    };
    open_view(KEY_WOW64_32KEY, KEY_QUERY_VALUE)?;
    open_view(KEY_WOW64_64KEY, access)
}

#[cfg(feature = "native-predecessor-fixture")]
pub fn reserve_fresh_native_fixture(
    prior: &crate::NativeFixturePredecessor,
) -> Result<(), RegistrationError> {
    let programs = known_programs_folder()?;
    open_fresh_native(&programs, crate::NativeFixturePredecessor::VERSION, KEY_QUERY_VALUE)?;
    crate::activate::reserve_native_fixture_stage(&programs, prior.ownership())
        .map_err(RegistrationError::Activation)
}

#[cfg(feature = "native-predecessor-fixture")]
pub enum PublishedNativeFixture {
    PriorNativeRemoved,
    PriorCleanupIncomplete,
    ReopenFailed,
}

#[cfg(feature = "native-predecessor-fixture")]
pub fn publish_fresh_native_fixture(
    prior: &crate::NativeFixturePredecessor,
    next: &Inventory,
) -> Result<PublishedNativeFixture, RegistrationError> {
    use crate::NativeFixturePredecessor as Fixture;
    let programs = known_programs_folder()?;
    let key = open_fresh_native(&programs, Fixture::VERSION, KEY_QUERY_VALUE | KEY_SET_VALUE)?;
    let check = || {
        crate::activate::require_desktop_closed().map_err(|_| ())?;
        open_fresh_native(&programs, Fixture::VERSION, KEY_QUERY_VALUE).map_err(|_| ())?;
        key.require_string("DisplayVersion", OsStr::new(Fixture::VERSION)).map_err(|_| ())
    };
    crate::activate::activate_native_fixture(
        &programs,
        prior.ownership(),
        next,
        || check(),
        || {
            check()?;
            // Every other field and both installed shortcut paths are stable.
            // A single registry write makes rollback independent of multi-field
            // registration restoration.
            key.write("DisplayVersion", Some(&Value::string(OsStr::new(Fixture::TARGET))))
                .map_err(|_| ())
        },
    ).map_err(RegistrationError::Activation)?;
    if crate::activate::require_desktop_closed().is_err()
        || open_fresh_native(&programs, Fixture::TARGET, KEY_QUERY_VALUE).is_err()
        || crate::retirement::retire_verified_native_fixture(&programs, prior.ownership(), next).is_err()
    {
        return Ok(PublishedNativeFixture::PriorCleanupIncomplete);
    }
    if open_fresh_native(&programs, Fixture::TARGET, KEY_QUERY_VALUE).is_err()
        || reopen_verified_desktop(&programs, next).is_err()
    {
        return Ok(PublishedNativeFixture::ReopenFailed);
    }
    Ok(PublishedNativeFixture::PriorNativeRemoved)
}
