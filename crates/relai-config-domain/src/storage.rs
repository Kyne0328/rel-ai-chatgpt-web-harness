//! Owner-checked descriptor-relative config reads, shared with the existing
//! application publication layer. No function creates, writes or repairs files.
use serde_json::Value;
use std::{
    ffi::{CStr, CString, OsStr},
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::{Component, Path},
};

pub use crate::CONFIG_LIMIT;

pub fn state_too_large() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Configuration is too large.")
}

pub fn changed() -> io::Error {
    io::Error::other("Configuration changed while it was being read.")
}

pub fn c_name(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Invalid config path."))
}

fn open_read(parent: &File, name: &CStr, flags: libc::c_int) -> io::Result<File> {
    let leaf = name.to_bytes();
    if leaf.is_empty() || matches!(leaf, b"." | b"..") || leaf.contains(&b'/') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid config path.",
        ));
    }
    // Every caller supplies a fixed read-only flag set; there is no write/create
    // entry point. The caller holds the parent fd and the C representation.
    let raw = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
            0o600 as libc::c_uint,
        )
    };
    if raw < 0 {
        Err(io::Error::last_os_error())
    } else {
        // SAFETY: openat returned a new descriptor owned by this call.
        Ok(unsafe { File::from_raw_fd(raw) })
    }
}

pub(crate) fn open_child_directory(
    parent: &File,
    name: &CStr,
    flags: libc::c_int,
) -> io::Result<File> {
    let permitted = libc::O_RDONLY | libc::O_DIRECTORY;
    #[cfg(target_os = "linux")]
    let permitted = permitted | libc::O_PATH;
    debug_assert_eq!(flags & !permitted, 0);
    open_read(parent, name, (flags & permitted) | libc::O_DIRECTORY)
}

pub fn owner() -> u32 {
    // SAFETY: geteuid takes no arguments and has no pointer preconditions.
    unsafe { libc::geteuid() }
}

pub fn own_regular(file: &File) -> io::Result<fs::Metadata> {
    let m = file.metadata()?;
    if m.is_file() && m.uid() == owner() && m.mode() & 0o022 == 0 && m.nlink() == 1 {
        Ok(m)
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Expected an owner-controlled, singly linked config file.",
        ))
    }
}

pub fn stamp(m: &fs::Metadata) -> (u64, u64, u64, i64, i64, i64, i64) {
    (
        m.dev(),
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    )
}

pub struct Snapshot {
    metadata: fs::Metadata,
    bytes: Vec<u8>,
}

impl Snapshot {
    pub fn metadata(&self) -> &fs::Metadata {
        &self.metadata
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

pub enum Slot {
    Missing,
    Invalid(Snapshot),
    Valid(Snapshot, Value),
}

pub fn check_directory_owner(dir: &File) -> io::Result<()> {
    let m = dir.metadata()?;
    if m.uid() != owner() || m.mode() & 0o022 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Config directory is not owner-controlled.",
        ));
    }
    Ok(())
}

pub fn open_directory(path: &Path) -> io::Result<File> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid config path.",
        ));
    }
    let mut dir = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open("/")?;
    for component in path.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(part) => {
                dir =
                    open_child_directory(&dir, &c_name(part)?, libc::O_RDONLY | libc::O_DIRECTORY)?
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Invalid config path.",
                ));
            }
        }
    }
    check_directory_owner(&dir)?;
    Ok(dir)
}

/// Open exactly one owner-controlled directory below a held descriptor.
/// The caller cannot pass open flags, compound paths or navigation entries.
#[cfg(target_os = "linux")]
pub fn owned_directory_at(parent: &File, name: &CStr) -> io::Result<File> {
    let dir = open_child_directory(parent, name, libc::O_RDONLY)?;
    check_directory_owner(&dir)?;
    Ok(dir)
}

pub fn existing(dir: &File, name: &CStr) -> io::Result<Option<(File, fs::Metadata)>> {
    match open_read(dir, name, libc::O_RDONLY) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Ok(file) => {
            let m = own_regular(&file)?;
            Ok(Some((file, m)))
        }
        Err(e) => Err(e),
    }
}

pub fn read_slot(dir: &File, name: &CStr) -> io::Result<Slot> {
    let Some((mut file, metadata)) = existing(dir, name)? else {
        return Ok(Slot::Missing);
    };
    if metadata.len() > CONFIG_LIMIT {
        return Err(state_too_large());
    }
    let mut bytes = Vec::new();
    (&mut file).take(CONFIG_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > CONFIG_LIMIT {
        return Err(state_too_large());
    }
    let snapshot = Snapshot { metadata, bytes };
    if snapshot.metadata.len() != snapshot.bytes.len() as u64
        || stamp(&snapshot.metadata) != stamp(&own_regular(&file)?)
    {
        return Err(changed());
    }
    verify_snapshot(dir, name, &snapshot)?;
    match serde_json::from_slice::<Value>(&snapshot.bytes) {
        Ok(value) if value.is_object() => Ok(Slot::Valid(snapshot, value)),
        _ => Ok(Slot::Invalid(snapshot)),
    }
}

pub fn verify_snapshot(dir: &File, name: &CStr, expected: &Snapshot) -> io::Result<()> {
    let Some((_, found)) = existing(dir, name)? else {
        return Err(changed());
    };
    if stamp(&found) != stamp(&expected.metadata) {
        return Err(changed());
    }
    Ok(())
}
