//! Swap only verified package trees under a pinned per-user Programs folder.
//! Keep the stock tree as recovery. No legacy process or deletion is used.
use crate::{CheckError, Inventory, is_indirect, pin_ancestors, verify_pinned_tree};
use std::{
    fs, io,
    mem::{offset_of, size_of},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path, Prefix},
    ptr::{copy_nonoverlapping, null_mut},
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    FILE_RENAME_INFO, FILE_SHARE_READ, FILE_SHARE_WRITE, FileRenameInfo, GetDriveTypeW,
    SetFileInformationByHandle,
};

pub const DEFAULT_FOLDER: &str = "Rel.AI MCP";
pub const STAGE_FOLDER: &str = "Rel.AI MCP.native-stage";
pub const RECOVERY_FOLDER: &str = "Rel.AI MCP.electron-backup";
#[cfg(feature = "native-predecessor-fixture")]
pub const NATIVE_RECOVERY_FOLDER: &str = "Rel.AI MCP.native-backup";

#[derive(Debug)]
pub enum ActivationError {
    Receipt(CheckError),
    RecoveryAlreadyExists,
    DirectoryOperation(io::Error),
    RegistrationChangedBeforeActivation,
    RestoredAfterCommitFailure,
    /// The trees are retained. Do not delete either location automatically.
    RecoveryRequired(io::Error),
}
impl From<CheckError> for ActivationError {
    fn from(error: CheckError) -> Self {
        Self::Receipt(error)
    }
}
impl From<io::Error> for ActivationError {
    fn from(error: io::Error) -> Self {
        Self::DirectoryOperation(error)
    }
}

pub(super) fn open_source(path: &Path) -> Result<fs::File, ActivationError> {
    let dir = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | DELETE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = dir.metadata()?;
    if !meta.is_dir() || is_indirect(&meta) {
        return Err(CheckError::InvalidLayout.into());
    }
    Ok(dir)
}

fn rename_no_replace(dir: &fs::File, target: &Path) -> io::Result<()> {
    let mut name: Vec<u16> = target.as_os_str().encode_wide().collect();
    if name.contains(&0) || !target.is_absolute() {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    let count =
        u32::try_from(name.len() * size_of::<u16>()).map_err(|_| io::ErrorKind::InvalidInput)?;
    name.push(0);
    let offset = offset_of!(FILE_RENAME_INFO, FileName);
    let bytes = offset + name.len() * size_of::<u16>();
    let api_size = u32::try_from(bytes).map_err(|_| io::ErrorKind::InvalidInput)?;
    let mut buf = vec![0u64; bytes.div_ceil(size_of::<u64>())];
    let info = buf.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: aligned storage covers the fixed header and complete UTF-16
    // tail. The exact source and the target's ancestors remain pinned.
    let result = unsafe {
        (*info).Anonymous.ReplaceIfExists = false;
        (*info).RootDirectory = null_mut();
        (*info).FileNameLength = count;
        copy_nonoverlapping(
            name.as_ptr(),
            buf.as_mut_ptr().cast::<u8>().add(offset).cast::<u16>(),
            name.len(),
        );
        SetFileInformationByHandle(dir.as_raw_handle(), FileRenameInfo, info.cast(), api_size)
    };
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

pub(super) fn fixed_programs_folder(path: &Path) -> Result<(), ActivationError> {
    if path.file_name().and_then(|x| x.to_str()) != Some("Programs") {
        return Err(CheckError::InvalidLayout.into());
    }
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err(CheckError::InvalidLayout.into());
    };
    let drive = match prefix.kind() {
        Prefix::Disk(d) | Prefix::VerbatimDisk(d) => d,
        _ => return Err(CheckError::InvalidLayout.into()),
    };
    let root = [drive as u16, b':' as u16, b'\\' as u16, 0];
    // SAFETY: root is a NUL-terminated drive root. DRIVE_FIXED = 3.
    if unsafe { GetDriveTypeW(root.as_ptr()) } != 3 {
        return Err(CheckError::InvalidLayout.into());
    }
    Ok(())
}

/// Only inspect the known executable name. Do not read command lines or data.
fn desktop_is_running() -> Result<bool, ActivationError> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
    };
    let shot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if shot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error().into());
    }
    let result = (|| -> Result<bool, ActivationError> {
        let mut row = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..PROCESSENTRY32W::default()
        };
        let mut found = unsafe { Process32FirstW(shot, &mut row) };
        while found != 0 {
            let end = row
                .szExeFile
                .iter()
                .position(|&n| n == 0)
                .unwrap_or(row.szExeFile.len());
            if String::from_utf16_lossy(&row.szExeFile[..end])
                .eq_ignore_ascii_case("Rel.AI MCP.exe")
            {
                return Ok(true);
            }
            found = unsafe { Process32NextW(shot, &mut row) };
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
            return Err(error.into());
        }
        Ok(false)
    })();
    unsafe { CloseHandle(shot) };
    result
}

pub fn require_desktop_closed() -> Result<(), ActivationError> {
    if desktop_is_running()? {
        return Err(io::Error::other("close Rel.AI MCP before upgrading").into());
    }
    Ok(())
}

pub fn await_updater_desktop_exit() -> Result<(), ActivationError> {
    use std::time::{Duration, Instant};
    // The existing updater starts the installer and then quits the app.
    // Let that ordinary close finish; never terminate or ignore a process.
    let deadline = Instant::now() + Duration::from_secs(15);
    while desktop_is_running()? {
        if Instant::now() >= deadline {
            return Err(io::Error::other("close Rel.AI MCP before upgrading").into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// Reopen only the exact published native executable. This is called after
/// stock retirement and a fresh check of native registration.
pub(crate) fn reopen_verified_desktop(
    programs: &Path,
    native: &Inventory,
) -> Result<(), ActivationError> {
    use crate::{open_file_no_reparse, pin_ancestors_with, pin_directory_with_access};
    use sha2::{Digest, Sha256};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_LIST_DIRECTORY, GetFileInformationByHandle,
    };
    fixed_programs_folder(programs)?;
    let install = programs.join(DEFAULT_FOLDER);
    // Participate in sharing checks; attribute-only access is not a pin.
    // Do not allow ancestor renames during process creation.
    let _pins = pin_ancestors_with(&install, |dir| {
        pin_directory_with_access(dir, FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
    })?;
    let exe = install.join("Rel.AI MCP.exe");
    let (size, digest) = native
        .files
        .get("rel.ai mcp.exe")
        .ok_or(CheckError::MissingMember)?;
    let mut file = open_file_no_reparse(&exe)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the exact read handle stays open through process creation;
    // the structure is valid caller-owned out storage.
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
    if ok == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let mut sha = Sha256::new();
    if info.nNumberOfLinks != 1
        || file.metadata()?.len() != *size
        || io::copy(&mut file, &mut sha)? != *size
        || format!("{:x}", sha.finalize()) != *digest
    {
        return Err(CheckError::FileMismatch.into());
    }
    require_desktop_closed()?;
    // Same interactive user's token and inherited environment; no shell,
    // alternate executable or user-supplied arguments.
    std::process::Command::new(&exe)
        .current_dir(&install)
        .spawn()?;
    drop(file);
    Ok(())
}

/// Reserve an empty fixed sibling for the native installer. It never replaces
/// an existing stage and does not move the verified stock install.
pub fn reserve_stage(programs: &Path, stock: &Inventory) -> Result<(), ActivationError> {
    reserve_stage_for(programs, stock, RECOVERY_FOLDER)
}

#[cfg(feature = "native-predecessor-fixture")]
pub fn reserve_native_fixture_stage(programs: &Path, prior: &Inventory) -> Result<(), ActivationError> {
    require_absent_backup(&programs.join(RECOVERY_FOLDER))?;
    reserve_stage_for(programs, prior, NATIVE_RECOVERY_FOLDER)
}

fn reserve_stage_for(
    programs: &Path, predecessor: &Inventory, recovery_name: &str,
) -> Result<(), ActivationError> {
    fixed_programs_folder(programs)?;
    let _pins = pin_ancestors(programs)?;
    require_absent_backup(&programs.join(recovery_name))?;
    crate::verify_tree(&programs.join(DEFAULT_FOLDER), predecessor)?;
    fs::create_dir(programs.join(STAGE_FOLDER))?;
    Ok(())
}

fn require_absent_backup(path: &Path) -> Result<(), ActivationError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(ActivationError::RecoveryAlreadyExists),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}
/// Callers supply the known per-user Programs folder (not a registry path),
/// two authenticated inventories, and registration work that restores its
/// own changes on error. The recovery copy remains even on success.
pub fn activate_staged(
    programs: &Path,
    stock: &Inventory,
    native: &Inventory,
    check_registration: impl FnOnce() -> Result<(), ()>,
    publish_registration: impl FnOnce() -> Result<(), ()>,
) -> Result<(), ActivationError> {
    activate_staged_for(programs, stock, native, RECOVERY_FOLDER, check_registration, publish_registration)
}

#[cfg(feature = "native-predecessor-fixture")]
pub fn activate_native_fixture(
    programs: &Path,
    prior: &Inventory,
    next: &Inventory,
    check_registration: impl FnOnce() -> Result<(), ()>,
    publish_registration: impl FnOnce() -> Result<(), ()>,
) -> Result<(), ActivationError> {
    require_absent_backup(&programs.join(RECOVERY_FOLDER))?;
    activate_staged_for(programs, prior, next, NATIVE_RECOVERY_FOLDER, check_registration, publish_registration)
}

fn activate_staged_for(
    programs: &Path,
    stock: &Inventory,
    native: &Inventory,
    recovery_name: &str,
    check_registration: impl FnOnce() -> Result<(), ()>,
    publish_registration: impl FnOnce() -> Result<(), ()>,
) -> Result<(), ActivationError> {
    fixed_programs_folder(programs)?;
    let _ancestors = pin_ancestors(programs)?;
    let canonical = programs.join(DEFAULT_FOLDER);
    let stage = programs.join(STAGE_FOLDER);
    let backup = programs.join(recovery_name);
    require_absent_backup(&backup)?;
    let old = open_source(&canonical)?;
    let new = open_source(&stage)?;
    verify_pinned_tree(&canonical, stock, Vec::new())?;
    verify_pinned_tree(&stage, native, Vec::new())?;
    check_registration().map_err(|_| ActivationError::RegistrationChangedBeforeActivation)?;
    rename_no_replace(&old, &backup)?;
    if let Err(error) = rename_no_replace(&new, &canonical) {
        rename_no_replace(&old, &canonical).map_err(ActivationError::RecoveryRequired)?;
        return Err(error.into());
    }
    if publish_registration().is_err() {
        rename_no_replace(&new, &stage).map_err(ActivationError::RecoveryRequired)?;
        rename_no_replace(&old, &canonical).map_err(ActivationError::RecoveryRequired)?;
        return Err(ActivationError::RestoredAfterCommitFailure);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::Fixture;
    use sha2::{Digest, Sha256};

    fn receipt(data: &[u8]) -> Inventory {
        crate::parse(format!(r#"{{"schemaVersion":1,"directories":[],"files":[{{"path":"fixture.txt","size":{},"sha256":"{:x}"}}]}}"#, data.len(), Sha256::digest(data)).as_bytes()).unwrap()
    }
    fn exercise(preflight: bool, publish: bool) {
        let fixture = Fixture::new();
        let parent = fixture.0.join("Programs");
        let old = parent.join(DEFAULT_FOLDER);
        let new = parent.join(STAGE_FOLDER);
        let backup = parent.join(RECOVERY_FOLDER);
        fs::create_dir(&parent).unwrap();
        fs::create_dir(&old).unwrap();
        fs::create_dir(&new).unwrap();
        fs::write(old.join("fixture.txt"), b"stock").unwrap();
        fs::write(new.join("fixture.txt"), b"native").unwrap();
        let result = activate_staged(
            &parent,
            &receipt(b"stock"),
            &receipt(b"native"),
            || if preflight { Ok(()) } else { Err(()) },
            || if publish { Ok(()) } else { Err(()) },
        );
        let old_contents = fs::read(old.join("fixture.txt")).unwrap();
        let backup_contents = fs::read(backup.join("fixture.txt")).ok();
        let stage_contents = fs::read(new.join("fixture.txt")).ok();
        for child in [&old, &new, &backup] {
            let _ = fs::remove_file(child.join("fixture.txt"));
            let _ = fs::remove_dir(child);
        }
        fs::remove_dir(parent).unwrap();
        if !preflight {
            assert!(
                matches!(
                    result,
                    Err(ActivationError::RegistrationChangedBeforeActivation)
                ),
                "{result:?}"
            );
            assert_eq!(old_contents, b"stock");
            assert_eq!(stage_contents.as_deref(), Some(&b"native"[..]));
            assert!(backup_contents.is_none());
        } else if publish {
            assert!(result.is_ok(), "{result:?}");
            assert_eq!(old_contents, b"native");
            assert_eq!(backup_contents.as_deref(), Some(&b"stock"[..]));
            assert!(stage_contents.is_none());
        } else {
            assert!(
                matches!(result, Err(ActivationError::RestoredAfterCommitFailure)),
                "{result:?}"
            );
            assert_eq!(old_contents, b"stock");
            assert_eq!(stage_contents.as_deref(), Some(&b"native"[..]));
            assert!(backup_contents.is_none());
        }
    }
    #[test]
    fn activates_and_retains_stock_recovery() {
        exercise(true, true);
    }
    #[test]
    fn restores_stock_if_registration_does_not_publish() {
        exercise(true, false);
    }
    #[test]
    fn leaves_both_trees_in_place_if_registration_changes_before_activation() {
        exercise(false, true);
    }

    #[cfg(feature = "native-predecessor-fixture")]
    #[test]
    fn native_fixture_restores_prior_on_registration_failure() {
        let fixture = Fixture::new();
        let programs = fixture.0.join("Programs");
        let old = programs.join(DEFAULT_FOLDER);
        let staged = programs.join(STAGE_FOLDER);
        fs::create_dir_all(&old).unwrap();
        fs::create_dir(&staged).unwrap();
        fs::write(old.join("fixture.txt"), b"prior-native").unwrap();
        fs::write(staged.join("fixture.txt"), b"next-native").unwrap();
        let result = activate_native_fixture(
            &programs, &receipt(b"prior-native"), &receipt(b"next-native"),
            || Ok(()), || Err(()),
        );
        assert!(matches!(result, Err(ActivationError::RestoredAfterCommitFailure)));
        assert_eq!(fs::read(old.join("fixture.txt")).unwrap(), b"prior-native");
        assert_eq!(fs::read(staged.join("fixture.txt")).unwrap(), b"next-native");
        assert!(!programs.join(NATIVE_RECOVERY_FOLDER).exists());
        assert!(!programs.join(RECOVERY_FOLDER).exists());
    }

    #[test]
    fn blocked_rollback_keeps_the_original_recovery_and_the_unowned_blocker() {
        let fixture = Fixture::new();
        let parent = fixture.0.join("Programs");
        let live = parent.join(DEFAULT_FOLDER);
        let stage = parent.join(STAGE_FOLDER);
        let backup = parent.join(RECOVERY_FOLDER);
        fs::create_dir(&parent).unwrap();
        fs::create_dir(&live).unwrap();
        fs::create_dir(&stage).unwrap();
        fs::write(live.join("fixture.txt"), b"stock").unwrap();
        fs::write(stage.join("fixture.txt"), b"native").unwrap();
        let result = activate_staged(
            &parent,
            &receipt(b"stock"),
            &receipt(b"native"),
            || Ok(()),
            || {
                // A different process occupied the original stage name after
                // the swap. The rollback must not replace or remove it.
                fs::create_dir(&stage).unwrap();
                fs::write(stage.join("blocker.txt"), b"unowned").unwrap();
                Err(())
            },
        );
        let preserved = fs::read(backup.join("fixture.txt")).unwrap();
        let native = fs::read(live.join("fixture.txt")).unwrap();
        let sentinel = fs::read(stage.join("blocker.txt")).unwrap();
        for (directory, file) in [
            (&live, "fixture.txt"),
            (&backup, "fixture.txt"),
            (&stage, "blocker.txt"),
        ] {
            fs::remove_file(directory.join(file)).unwrap();
            fs::remove_dir(directory).unwrap();
        }
        fs::remove_dir(parent).unwrap();
        assert!(
            matches!(result, Err(ActivationError::RecoveryRequired(_))),
            "{result:?}"
        );
        assert_eq!(preserved, b"stock");
        assert_eq!(native, b"native");
        assert_eq!(sentinel, b"unowned");
    }
}
