//! Read only the configured local NTFS primary. Do not follow reparse points,
//! use named streams, open remote paths, or fall back to backups or credentials.
use super::{ConfigLocation, doctor::DirectoryStatus};
mod windows_read;
pub use windows_read::PinnedWindowsDirectory;
use crate::CONFIG_LIMIT;
use serde_json::Value;
use std::{
    ffi::{OsStr, c_void},
    fs::File,
    io::{self, Read},
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, Prefix},
    ptr::{null, null_mut},
};
use windows_sys::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_REPARSE_POINT,
            FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
        },
    },
    Win32::{
        Foundation::{HANDLE, LocalFree, OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, UNICODE_STRING},
        Security::{
            ACCESS_ALLOWED_ACE, ACE_HEADER,
            Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
            DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetTokenInformation, IsValidAcl,
            IsValidSid, IsWellKnownSid, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
            TOKEN_QUERY, TOKEN_USER, TokenUser, WinBuiltinAdministratorsSid, WinLocalSystemSid,
        },
        Storage::FileSystem::{
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_BASIC_INFO, FILE_ID_INFO,
            FILE_INFO_BY_HANDLE_CLASS, FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_SHARE_DELETE,
            FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STANDARD_INFO, FILE_TRAVERSE, FILE_TYPE_DISK,
            FileBasicInfo, FileIdInfo, FileStandardInfo, GetFileInformationByHandleEx, GetFileType,
            GetVolumeInformationByHandleW, QueryDosDeviceW,
        },
        System::{
            IO::IO_STATUS_BLOCK,
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    },
};

const READ_CONTROL: u32 = 0x0002_0000;
const SYNCHRONIZE: u32 = 0x0010_0000;
// FILE_WRITE_DATA/APPEND_DATA/WRITE_EA/DELETE_CHILD/WRITE_ATTRIBUTES plus
// DELETE, WRITE_DAC, WRITE_OWNER and generic write/all.
const WRITABLE: u32 = 0x500d_0156;
const MAX_DEPTH: usize = 128;

fn invalid_path() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "Unsupported local configuration path.",
    )
}

fn refused() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Expected an owner-controlled local configuration.",
    )
}

fn changed() -> io::Error {
    io::Error::other("Configuration changed while it was being read.")
}

pub(super) fn validate_selection(path: &Path) -> io::Result<()> {
    let prefix = path.components().next();
    match prefix {
        Some(Component::Prefix(p))
            if path.is_absolute()
                && matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) =>
        {
            Ok(())
        }
        Some(Component::Prefix(_) | Component::RootDir) => Err(invalid_path()),
        _ => Ok(()),
    }
}

fn component(name: &OsStr) -> io::Result<Vec<u16>> {
    let units: Vec<_> = name.encode_wide().collect();
    if units.is_empty()
        || units.len() > 255
        || units
            .iter()
            .any(|n| *n < 32 || [34, 42, 47, 58, 60, 62, 63, 92, 124].contains(n))
        || matches!(units.last(), Some(32 | 46))
    {
        return Err(invalid_path());
    }
    let stem = String::from_utf16_lossy(&units);
    let stem = stem
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|p| {
        stem.strip_prefix(p).is_some_and(|n| {
            ["1", "2", "3", "4", "5", "6", "7", "8", "9", "¹", "²", "³"].contains(&n)
        })
    }) {
        return Err(invalid_path());
    }
    Ok(units)
}

fn nt_open(
    root: Option<&OwnedHandle>,
    name: Vec<u16>,
    directory: bool,
    access: u32,
) -> io::Result<OwnedHandle> {
    nt_open_with_sharing(root, name, directory, access, !directory)
}

fn nt_open_with_sharing(
    root: Option<&OwnedHandle>,
    name: Vec<u16>,
    directory: bool,
    access: u32,
    share_delete: bool,
) -> io::Result<OwnedHandle> {
    let mut share = FILE_SHARE_READ | FILE_SHARE_WRITE;
    if share_delete {
        // File readers recheck the path after observing data. A persisted
        // directory witness must not prevent unrelated workspace renames.
        share |= FILE_SHARE_DELETE;
    }
    nt_open_shared(root, name, directory, access, share)
}

fn nt_open_shared(
    root: Option<&OwnedHandle>,
    mut name: Vec<u16>,
    directory: bool,
    access: u32,
    share: u32,
) -> io::Result<OwnedHandle> {
    let size = u16::try_from(name.len() * 2).map_err(|_| invalid_path())?;
    let name = UNICODE_STRING {
        Length: size,
        MaximumLength: size,
        Buffer: name.as_mut_ptr(),
    };
    let attrs = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: root.map_or(null_mut(), AsRawHandle::as_raw_handle),
        ObjectName: &name,
        Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        SecurityDescriptor: null(),
        SecurityQualityOfService: null(),
    };
    let mut h: HANDLE = null_mut();
    let mut status = IO_STATUS_BLOCK::default();
    // SAFETY: pointers refer to live storage, and the only disposition is
    // FILE_OPEN. Withholding delete sharing pins each open directory's name.
    let result = unsafe {
        NtCreateFile(
            &mut h,
            access | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            &attrs,
            &mut status,
            null(),
            0,
            share,
            FILE_OPEN,
            FILE_SYNCHRONOUS_IO_NONALERT
                | FILE_OPEN_REPARSE_POINT
                | if directory {
                    FILE_DIRECTORY_FILE
                } else {
                    FILE_NON_DIRECTORY_FILE
                },
            null(),
            0,
        )
    };
    if result < 0 || h.is_null() {
        return Err(match result as u32 {
            0xc000_0034 | 0xc000_003a => io::Error::from(io::ErrorKind::NotFound),
            0xc000_0103 => io::Error::from(io::ErrorKind::NotADirectory),
            _ => refused(),
        });
    }
    // SAFETY: this successful call returned a newly owned HANDLE.
    let handle = unsafe { OwnedHandle::from_raw_handle(h) };
    let basic: FILE_BASIC_INFO = information(&handle, FileBasicInfo)?;
    // SAFETY: handle is a live HANDLE; this requests no file data.
    if unsafe { GetFileType(handle.as_raw_handle()) } != FILE_TYPE_DISK
        || basic.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (basic.FileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != directory
    {
        return Err(refused());
    }
    Ok(handle)
}

fn information<T: Default>(
    file: &impl AsRawHandle,
    class: FILE_INFO_BY_HANDLE_CLASS,
) -> io::Result<T> {
    let mut info = T::default();
    // SAFETY: private callers pair Win32 classes with matching POD output
    // structures, live handle, and an exact-size buffer.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            class,
            (&mut info as *mut T).cast(),
            size_of::<T>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

fn volume(drive: u8, access: u32) -> io::Result<OwnedHandle> {
    let dos = [u16::from(drive), 58, 0];
    let mut buf = [0u16; 1024];
    // SAFETY: dos is NUL-terminated; buf is valid writable storage.
    let len = unsafe { QueryDosDeviceW(dos.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    if len == 0 {
        return Err(refused());
    }
    let len = buf.iter().position(|n| *n == 0).ok_or_else(refused)?;
    let target = String::from_utf16(&buf[..len]).map_err(|_| refused())?;
    // Refuse SUBST, remote paths and arbitrary DOS-device aliases. Open the
    // physical volume root directly, not by resolving a second drive string.
    if !target
        .strip_prefix(r"\Device\HarddiskVolume")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(refused());
    }
    let handle = nt_open(
        None,
        format!("{target}\\").encode_utf16().collect(),
        true,
        access,
    )?;
    let mut fs_name = [0u16; 16];
    // SAFETY: handle is live; only the filesystem-name output is requested.
    if unsafe {
        GetVolumeInformationByHandleW(
            handle.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            fs_name.as_mut_ptr(),
            fs_name.len() as u32,
        )
    } == 0
        || fs_name[..5] != [78, 84, 70, 83, 0]
    {
        return Err(refused());
    }
    Ok(handle)
}

type FileIdentity = (u64, [u8; 16]);
fn identity(file: &impl AsRawHandle) -> io::Result<FileIdentity> {
    let id: FILE_ID_INFO = information(file, FileIdInfo)?;
    Ok((id.VolumeSerialNumber, id.FileId.Identifier))
}

struct Directory(Vec<OwnedHandle>);

impl Directory {
    fn open(path: &Path, owner_check: bool) -> io::Result<Self> {
        let mut part = path.components();
        let Some(Component::Prefix(prefix)) = part.next() else {
            return Err(invalid_path());
        };
        let drive = match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter,
            _ => return Err(invalid_path()),
        };
        if part.next() != Some(Component::RootDir) {
            return Err(invalid_path());
        }
        let mut parts = part.peekable();
        let open_access = |is_last| {
            FILE_TRAVERSE
                | if owner_check && is_last {
                    READ_CONTROL
                } else {
                    0
                }
        };
        let mut handles = vec![volume(drive, open_access(parts.peek().is_none()))?];
        while let Some(next) = parts.next() {
            if handles.len() > MAX_DEPTH {
                return Err(invalid_path());
            }
            let Component::Normal(name) = next else {
                return Err(invalid_path());
            };
            handles.push(nt_open(
                handles.last(),
                component(name)?,
                true,
                open_access(parts.peek().is_none()),
            )?);
        }
        let found = Self(handles);
        if owner_check {
            controlled(found.leaf())?;
        }
        Ok(found)
    }

    fn leaf(&self) -> &OwnedHandle {
        self.0.last().expect("opened from volume root")
    }

    fn identities(&self) -> io::Result<Vec<FileIdentity>> {
        self.0.iter().map(identity).collect()
    }
}

pub(super) fn directory_status(path: &Path) -> DirectoryStatus {
    match Directory::open(path, false) {
        Ok(_) => DirectoryStatus::Present,
        Err(e) if e.kind() == io::ErrorKind::NotFound => DirectoryStatus::Missing,
        Err(e) if e.kind() == io::ErrorKind::NotADirectory => DirectoryStatus::NotDirectory,
        Err(_) => DirectoryStatus::Unavailable,
    }
}

struct SecurityDescriptor(PSECURITY_DESCRIPTOR);
impl Drop for SecurityDescriptor {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: GetSecurityInfo allocates this output with LocalAlloc.
            unsafe { LocalFree(self.0.cast()) };
        }
    }
}

fn controlled(file: &impl AsRawHandle) -> io::Result<()> {
    let mut token = null_mut();
    // SAFETY: current process is a pseudohandle; only query rights requested.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(refused());
    }
    // SAFETY: success returned ownership of the token handle.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut size = 0;
    // SAFETY: zero-sized probe reports the needed size.
    unsafe { GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut size) };
    if !(size_of::<TOKEN_USER>() as u32..=4096).contains(&size) {
        return Err(refused());
    }
    let mut storage = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
    // SAFETY: buffer is aligned for TOKEN_USER and holds at least size bytes.
    let me = unsafe {
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            storage.as_mut_ptr().cast(),
            size,
            &mut size,
        ) == 0
        {
            return Err(refused());
        }
        (*(storage.as_ptr().cast::<TOKEN_USER>())).User.Sid
    };

    let mut owner = null_mut();
    let mut acl = null_mut();
    let mut sd = SecurityDescriptor(null_mut());
    // SAFETY: output pointers stay within the owned returned descriptor;
    // neither this function nor any caller changes access flags or its DACL.
    unsafe {
        if GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut sd.0,
        ) != 0
            || owner.is_null()
            || acl.is_null()
            || IsValidSid(owner) == 0
            || IsValidSid(me) == 0
            || EqualSid(owner, me) == 0
            || IsValidAcl(acl) == 0
        {
            return Err(refused());
        }
        for i in 0..u32::from((*acl).AceCount) {
            let mut ace: *mut c_void = null_mut();
            if GetAce(acl, i, &mut ace) == 0 || ace.is_null() {
                return Err(refused());
            }
            let header = &*ace.cast::<ACE_HEADER>();
            // Inherit-only rules grant nothing on this object, and every
            // protected child has its own checked effective DACL.
            if header.AceFlags & 0x08 != 0 || header.AceType == 1 {
                continue;
            }
            // Refuse unrecognized/effective ACE kinds instead of guessing
            // about object-specific or conditional write permissions.
            if header.AceType != 0 || usize::from(header.AceSize) < size_of::<ACCESS_ALLOWED_ACE>()
            {
                return Err(refused());
            }
            let allow = &*ace.cast::<ACCESS_ALLOWED_ACE>();
            if allow.Mask & WRITABLE == 0 {
                continue;
            }
            let start = (&raw const allow.SidStart).cast::<u8>();
            let sid_bytes = usize::from(header.AceSize) - 8;
            if sid_bytes < 8 || 8 + 4 * usize::from(*start.add(1)) > sid_bytes {
                return Err(refused());
            }
            let sid = start.cast_mut().cast();
            if IsValidSid(sid) == 0
                || !(EqualSid(sid, me) != 0
                    || IsWellKnownSid(sid, WinLocalSystemSid) != 0
                    || IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0)
            {
                return Err(refused());
            }
        }
    }
    Ok(())
}

#[derive(Eq, PartialEq)]
struct Stamp(FileIdentity, i64, i64, i64, i64);

fn stamp(h: &impl AsRawHandle) -> io::Result<Stamp> {
    let attrs: FILE_BASIC_INFO = information(h, FileBasicInfo)?;
    let std: FILE_STANDARD_INFO = information(h, FileStandardInfo)?;
    if attrs.FileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0
        || std.NumberOfLinks != 1
        || std.DeletePending
        || std.EndOfFile < 0
    {
        return Err(refused());
    }
    Ok(Stamp(
        identity(h)?,
        attrs.CreationTime,
        attrs.LastWriteTime,
        attrs.ChangeTime,
        std.EndOfFile,
    ))
}

struct Slot {
    _handle: File,
    expected: Stamp,
    raw: Value,
}

pub(super) struct Observation {
    directory: Option<Directory>,
    slot: Option<Slot>,
}

fn parent(location: &ConfigLocation) -> io::Result<Option<Directory>> {
    let path = location.absolute_path().parent().ok_or_else(invalid_path)?;
    match Directory::open(path, true) {
        Ok(dir) => Ok(Some(dir)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn existing(
    location: &ConfigLocation,
    directory: &Directory,
) -> io::Result<Option<(OwnedHandle, Stamp)>> {
    let name = component(
        location
            .absolute_path()
            .file_name()
            .ok_or_else(invalid_path)?,
    )?;
    match nt_open(
        Some(directory.leaf()),
        name,
        false,
        FILE_READ_DATA | READ_CONTROL,
    ) {
        Ok(handle) => {
            controlled(&handle)?;
            let metadata = stamp(&handle)?;
            Ok(Some((handle, metadata)))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

impl Observation {
    pub(super) fn read(location: &ConfigLocation) -> io::Result<Self> {
        Self::read_bounded(location, CONFIG_LIMIT)
    }

    fn read_bounded(location: &ConfigLocation, limit: u64) -> io::Result<Self> {
        let limit = limit.min(CONFIG_LIMIT);
        let path = location.absolute_path();
        // A malformed leaf is not an innocent missing config, even when its
        // parent doesn't exist.
        component(path.file_name().ok_or_else(invalid_path)?)?;
        let directory = parent(location)?;
        let mut slot = None;
        if let Some(dir) = &directory {
            if let Some((handle, expected)) = existing(location, dir)? {
                if expected.4 as u64 > limit {
                    return Err(io::Error::other("Configuration is too large."));
                }
                let mut file = File::from(handle);
                let mut bytes = Vec::new();
                (&mut file).take(limit + 1).read_to_end(&mut bytes)?;
                if bytes.len() as u64 > limit
                    || bytes.len() as i64 != expected.4
                    || stamp(&file)? != expected
                {
                    return Err(changed());
                }
                let raw = serde_json::from_slice::<Value>(&bytes)
                    .ok()
                    .filter(Value::is_object)
                    .ok_or_else(|| io::Error::other("Invalid primary configuration."))?;
                slot = Some(Slot {
                    _handle: file,
                    expected,
                    raw,
                });
            }
        }
        Ok(Self { directory, slot })
    }

    pub(super) fn raw(&self) -> io::Result<Option<&Value>> {
        Ok(self.slot.as_ref().map(|slot| &slot.raw))
    }

    pub(super) fn verify(&self, location: &ConfigLocation) -> io::Result<()> {
        match (&self.directory, parent(location)?) {
            (None, None) => Ok(()),
            (Some(before), Some(now)) if before.identities()? == now.identities()? => {
                match (&self.slot, existing(location, &now)?) {
                    (None, None) => Ok(()),
                    (Some(slot), Some((_, metadata))) if slot.expected == metadata => Ok(()),
                    _ => Err(changed()),
                }
            }
            _ => Err(changed()),
        }
    }
}

/// A short-lived Portable Restart fence, never a general profile lock.
/// The successor holds it from before its claim through authenticated startup.
pub struct WindowsPortableRestartHold {
    observation: Observation,
    files: Vec<(OwnedHandle, Stamp)>,
    epoch: String,
}

impl WindowsPortableRestartHold {
    pub fn epoch(&self) -> &str {
        &self.epoch
    }

    pub fn verify(&self, location: &ConfigLocation) -> io::Result<()> {
        self.observation.verify(location)?;
        for (file, expected) in &self.files {
            if stamp(file)? != *expected {
                return Err(changed());
            }
        }
        Ok(())
    }
}

impl ConfigLocation {
    /// Borrow the same owner-checked primary through a desktop action. This
    /// checks local policy, *not* principal, Work, app or session approval.
    /// The owner must supply its existing location and authenticated alias.
    /// Never return the raw configuration or fall back to a backup. The final
    /// check can fail after a mutation; callers must distinguish that case.
    pub fn with_verified_computer_control<T>(
        &self,
        workspace: &str,
        visit: impl FnOnce(&dyn Fn() -> io::Result<()>) -> T,
    ) -> io::Result<T> {
        let held = Observation::read(self)?;
        let raw = held.raw()?.ok_or_else(refused)?;
        if workspace.trim().is_empty() || !raw["workspaces"][workspace].is_object() {
            return Err(refused());
        }
        let normalized = self.normalize(raw)?;
        if normalized["computerControl"]["enabled"].as_bool() != Some(true)
            || !normalized["workspaces"][workspace].is_object()
        {
            return Err(refused());
        }
        let verify = || held.verify(self);
        verify()?;
        let result = visit(&verify);
        verify()?;
        Ok(result)
    }

    /// Bounded claim selection before the private profile exists. This
    /// never grants restart; the held on-disk epoch is checked separately.
    pub fn windows_portable_claim(&self) -> io::Result<String> {
        let default = self.home().join(".rel-ai-mcp");
        let state = self.state_override().unwrap_or(&default);
        let config = self.absolute_path();
        if !state.is_absolute() || config.parent() != Some(state) {
            return Err(refused());
        }
        let config = config.to_str().ok_or_else(refused)?;
        let state = state.to_str().ok_or_else(refused)?;
        if config.len() > 32768 || state.len() > 32768 {
            return Err(refused());
        }
        Ok(format!("{config}\0{state}"))
    }

    /// Private generation identity for a Windows Portable Restart. No
    /// credential bytes are read, and path-only identity is insufficient.
    pub fn windows_portable_restart_epoch(&self) -> io::Result<String> {
        self.with_windows_portable_restart_epoch(|epoch| Ok(epoch.to_owned()))
    }

    /// Keep the selected names pinned until a measured successor claims
    /// them, then recheck the same descriptor identities and timestamps.
    pub fn with_windows_portable_restart_epoch<T>(
        &self,
        visit: impl FnOnce(&str) -> io::Result<T>,
    ) -> io::Result<T> {
        let held = self.hold_windows_portable_restart_epoch()?;
        let result = visit(held.epoch());
        held.verify(self)?;
        result
    }

    pub fn hold_windows_portable_restart_epoch(&self) -> io::Result<WindowsPortableRestartHold> {
        use std::fmt::Write;
        fn encode(stamp: &Stamp, out: &mut String) {
            let Stamp((volume, file), created, written, changed, length) = stamp;
            let _ = write!(out, "{volume:016x}");
            for byte in file {
                let _ = write!(out, "{byte:02x}");
            }
            let _ = write!(out, "{created:016x}{written:016x}{changed:016x}{length:016x}");
        }
        let held = Observation::read(self)?;
        let config = held.raw()?.ok_or_else(refused)?;
        if config["version"].as_u64() != Some(7)
            || self.absolute_path().file_name() != Some(OsStr::new("config.json"))
        {
            return Err(refused());
        }
        let state = self.state_dir(config);
        if self.absolute_path().parent() != Some(state.as_path()) {
            return Err(refused());
        }
        let directory = held.directory.as_ref().ok_or_else(refused)?;
        let mut files = Vec::with_capacity(3);
        let mut epoch = String::with_capacity(336);
        for name in ["config.json", ".env", "connection.json"] {
            // Only these restart pins deny write and delete sharing. Request
            // read-data access so NTFS enforces file sharing even though we
            // never read credential bytes. Startup readers can still coexist.
            let leaf = nt_open_shared(
                Some(directory.leaf()),
                component(OsStr::new(name))?,
                false,
                FILE_READ_DATA | READ_CONTROL,
                FILE_SHARE_READ,
            )?;
            controlled(&leaf)?;
            let expected = stamp(&leaf)?;
            if expected.4 == 0 {
                return Err(refused());
            }
            encode(&expected, &mut epoch);
            files.push((leaf, expected));
        }
        let pins = WindowsPortableRestartHold {
            observation: held,
            files,
            epoch,
        };
        pins.verify(self)?;
        Ok(pins)
    }

    /// Read the explicitly configured Windows primary only after the same
    /// owner, ACL, reparse, and stable-identity checks used by Doctor.
    pub fn read_owned_windows_primary(&self, limit: u64) -> io::Result<Value> {
        let observed = Observation::read_bounded(self, limit)?;
        observed.verify(self)?;
        observed.slot.map(|slot| slot.raw)
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn refuses_nonlocal_names_and_streams_before_opening() {
        for path in [
            r"C:state\config.json",
            r"\state\config.json",
            r"\\server\share\config.json",
            r"\\.\C:\state\config.json",
            r"\\?\GLOBALROOT\Device\HarddiskVolume1\config.json",
        ] {
            assert!(validate_selection(Path::new(path)).is_err(), "{path}");
        }
        for leaf in [
            "NUL.json",
            "config.json:secret",
            "file. ",
            "COM¹.log",
            "dir\\config.json",
        ] {
            assert!(component(OsStr::new(leaf)).is_err(), "{leaf}");
        }
    }

    #[test]
    fn portable_restart_epoch_binds_config_and_credential_identity_without_reading_secret_bytes() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let loc = ConfigLocation::from_parts(root.clone(), root.clone(), None, None).unwrap();
        let state = root.join(".rel-ai-mcp");
        assert!(loc.windows_portable_claim().is_ok());
        assert!(loc.windows_portable_restart_epoch().is_err());
        fs::create_dir(&state).unwrap();
        let config = br#"{"version":7}"#;
        fs::write(loc.absolute_path(), config).unwrap();
        fs::write(state.join(".env"), b"inert-bearer-fixture").unwrap();
        assert!(loc.windows_portable_restart_epoch().is_err());
        fs::write(state.join("connection.json"), b"{}").unwrap();
        let epoch = loc.windows_portable_restart_epoch().unwrap();
        assert_eq!(loc.windows_portable_restart_epoch().unwrap(), epoch);
        let saved = state.join("old-config");
        fs::rename(loc.absolute_path(), &saved).unwrap();
        fs::write(loc.absolute_path(), config).unwrap();
        assert_ne!(loc.windows_portable_restart_epoch().unwrap(), epoch);
        fs::hard_link(state.join(".env"), state.join("linked-credential")).unwrap();
        assert!(loc.windows_portable_restart_epoch().is_err());
    }

    #[test]
    fn desktop_turn_requires_enabled_primary_and_rejects_same_byte_replacement() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let loc = ConfigLocation::from_parts(root.clone(), root.clone(), None, None).unwrap();
        let dir = root.join(".rel-ai-mcp");
        fs::create_dir(&dir).unwrap();
        let mut config = serde_json::json!({
            "version":7, "workspaces":{"repo":{"path":root}},
            "computerControl":{"enabled":"true"}
        });
        let bytes = serde_json::to_vec(&config).unwrap();
        fs::write(dir.join("config.json.bak"), &bytes).unwrap();
        let rejected = |alias| {
            assert!(
                loc.with_verified_computer_control(alias, |_| panic!("visited"))
                    .is_err()
            );
        };
        rejected("repo");
        for disabled in [
            serde_json::json!(false),
            serde_json::json!("false"),
            Value::Null,
        ] {
            config["computerControl"]["enabled"] = disabled;
            fs::write(loc.absolute_path(), serde_json::to_vec(&config).unwrap()).unwrap();
            rejected("repo");
        }
        fs::write(loc.absolute_path(), &bytes).unwrap();
        rejected("other");
        rejected("");
        let visit = loc.with_verified_computer_control("repo", |verify| {
            verify().unwrap();
            let replacement = dir.join("new-config");
            fs::write(&replacement, &bytes).unwrap();
            fs::rename(replacement, loc.absolute_path()).unwrap();
            assert!(verify().is_err());
            "must not disclose"
        });
        assert!(visit.is_err());
        assert_eq!(fs::read(loc.absolute_path()).unwrap(), bytes);
        assert!(
            loc.with_verified_computer_control("repo", |verify| verify().unwrap())
                .is_ok()
        );
    }

    // Run this in a user-owned local NTFS temp directory. For hosted Windows
    // admins, use the repository's per-process default-owner token helper.
    #[test]
    fn native_doctor_observes_saved_v7_without_repairs_and_refuses_changed_identity() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let loc = ConfigLocation::from_parts(root.clone(), root.clone(), None, None).unwrap();
        let state = root.join(".rel-ai-mcp");
        let project = root.join("synthetic-project");
        fs::create_dir(&state).unwrap();
        fs::create_dir(&project).unwrap();
        let saved = serde_json::json!({
            "version": 7,
            "stateDir": state,
            "workspaces": {"synthetic-private-alias": {"path": project}},
        });
        let bytes = serde_json::to_vec(&saved).unwrap();
        fs::write(loc.absolute_path(), &bytes).unwrap();
        let backup = state.join("config.json.bak");
        fs::write(&backup, b"ignored backup").unwrap();
        let report = loc.doctor().unwrap();
        assert_eq!(report["ok"], true);
        assert_eq!(report["checks"]["config"], "readable");
        assert_eq!(
            report["workspaces"],
            serde_json::json!([{"workspaceIndex":1,"ok":true}])
        );
        assert!(!report.to_string().contains("synthetic-private-alias"));
        assert!(!report.to_string().contains("synthetic-project"));
        assert_eq!(fs::read(loc.absolute_path()).unwrap(), bytes);
        assert_eq!(fs::read(&backup).unwrap(), b"ignored backup");

        let linked = state.join("second-name");
        fs::hard_link(loc.absolute_path(), &linked).unwrap();
        assert_eq!(
            loc.doctor().unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        fs::remove_file(linked).unwrap();

        let before = Observation::read(&loc).unwrap();
        let replacement = state.join("next-config");
        fs::write(&replacement, &bytes).unwrap();
        fs::rename(&replacement, loc.absolute_path()).unwrap();
        assert!(before.verify(&loc).is_err());
        assert_eq!(loc.doctor().unwrap()["ok"], true);
        drop(before);

        let redirected = root.join("redirected-config-dir");
        std::os::windows::fs::symlink_dir(&state, &redirected)
            .expect("native Windows test requires creation of the synthetic directory link");
        let redirected_loc = ConfigLocation::from_parts(
            root.clone(),
            root,
            Some(redirected.join("config.json").into_os_string()),
            None,
        )
        .unwrap();
        assert!(redirected_loc.doctor().is_err());

        // Grant write to Everyone on this disposable fixture only. No reads
        // through a weak DACL, even when the file is still owned by this user.
        let system = std::env::var_os("SystemRoot").expect("Windows runtime root");
        let icacls = std::path::PathBuf::from(system)
            .join("System32")
            .join("icacls.exe");
        assert!(
            std::process::Command::new(icacls)
                .arg(loc.absolute_path())
                .args(["/grant", "*S-1-1-0:(W)"])
                .output()
                .expect("change only the synthetic file's DACL")
                .status
                .success()
        );
        assert_eq!(
            loc.doctor().unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(fs::read(loc.absolute_path()).unwrap(), bytes);
        assert_eq!(fs::read(backup).unwrap(), b"ignored backup");
    }
}
