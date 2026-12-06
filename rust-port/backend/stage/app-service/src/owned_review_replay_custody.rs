//! Linux-only descriptor holder for one independently closed review checkpoint.
//! The caller is the admitted private replay owner, not an MCP bearer, HTTP
//! request, config file, or directory scan. The fixture launcher must establish
//! that the inherited descriptors come from its own closed disposable archive.

use sha2::{Digest, Sha256};
use std::{
    ffi::{CStr, CString},
    fs::{self, File, Metadata},
    io,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{ffi::OsStrExt, fs::{FileExt, MetadataExt}},
    },
    path::{Path, PathBuf},
};
use subtle::ConstantTimeEq;

// Keep the read bound aligned with the detached released DTO codec.
const MAX_RECORD: u64 = 128 * 1024;
const MAX_PATH: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Refused;
type Result<T> = std::result::Result<T, Refused>;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity {
    dev: u64,
    ino: u64,
    uid: u32,
    mode: u32,
}
impl Identity {
    fn of(meta: &Metadata) -> Self {
        Self { dev: meta.dev(), ino: meta.ino(), uid: meta.uid(), mode: meta.mode() }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Seal {
    identity: Identity,
    links: u64,
    len: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}
impl Seal {
    fn of(meta: &Metadata) -> Self {
        Self {
            identity: Identity::of(meta),
            links: meta.nlink(),
            len: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        }
    }
}

pub(super) struct ClosedReview<'owner> {
    workspace: File,
    directory: File,
    record: File,
    owner_is_current: &'owner dyn Fn() -> bool,
    uid: u32,
    workspace_path: PathBuf,
    directory_path: PathBuf,
    workspace_identity: Identity,
    directory_seal: Seal,
    record_seal: Seal,
    workspace_key: String,
    filename: CString,
    expected_raw_sha256: [u8; 32],
}

impl<'owner> ClosedReview<'owner> {
    pub(super) fn from_owner(
        workspace: OwnedFd,
        checkpoint_directory: OwnedFd,
        record: OwnedFd,
        checkpoint_id: &str,
        expected_workspace_key: &str,
        expected_raw_sha256: [u8; 32],
        owner_is_current: &'owner dyn Fn() -> bool,
    ) -> Result<Self> {
        if !owner_is_current() {
            return Err(Refused);
        }
        let filename = checkpoint_filename(checkpoint_id)?;
        let workspace = File::from(workspace);
        let directory = File::from(checkpoint_directory);
        let record = File::from(record);
        for file in [&workspace, &directory, &record] {
            protect_fd(file)?;
        }
        if read_status_flags(&record)? & libc::O_PATH != 0 {
            return Err(Refused);
        }
        let uid = effective_uid();
        let workspace_path = descriptor_path(&workspace)?;
        let directory_path = descriptor_path(&directory)?;
        let workspace_key = workspace_key(&workspace_path);
        if expected_workspace_key != workspace_key
            || directory_path.file_name().and_then(|name| name.to_str()) != Some(&*workspace_key)
            || directory_path.parent().and_then(Path::file_name)
                .and_then(|name| name.to_str()) != Some("review-checkpoints")
            || workspace_path.starts_with(&directory_path)
            || directory_path.starts_with(&workspace_path)
        {
            return Err(Refused);
        }
        let out = Self {
            workspace_identity: workspace_identity(&workspace, uid)?,
            directory_seal: directory_seal(&directory, uid)?,
            record_seal: record_seal(&record, uid)?,
            workspace,
            directory,
            record,
            owner_is_current,
            uid,
            workspace_path,
            directory_path,
            workspace_key,
            filename,
            expected_raw_sha256,
        };
        out.read_sealed()?;
        Ok(out)
    }

    /// The codec sees only the derived opaque key and exact approved bytes.
    /// It is trusted and must not publish a reply until this function succeeds.
    pub(super) fn with_record<T>(
        &self,
        consume: impl FnOnce(&str, &[u8]) -> T,
    ) -> Result<T> {
        let bytes = self.read_sealed()?;
        let value = consume(&self.workspace_key, &bytes);
        // Recheck the named slot, descriptor seals, exact raw digest, and
        // original owner after the codec has run but before publishing.
        self.read_sealed()?;
        Ok(value)
    }

    fn check(&self) -> Result<()> {
        if !(self.owner_is_current)()
            || self.uid != effective_uid()
            || descriptor_path(&self.workspace)? != self.workspace_path
            || descriptor_path(&self.directory)? != self.directory_path
            || workspace_identity(&self.workspace, self.uid)? != self.workspace_identity
            || directory_seal(&self.directory, self.uid)? != self.directory_seal
            || record_seal(&self.record, self.uid)? != self.record_seal
        {
            return Err(Refused);
        }
        // O_PATH inspects but does not open a FIFO, socket or device for I/O.
        // O_NOFOLLOW does not follow a symlink even with O_PATH: the returned
        // symlink inode cannot be the same sealed regular file.
        let named = open_slot(&self.directory, &self.filename)?;
        if record_seal(&named, self.uid)? != self.record_seal || !(self.owner_is_current)() {
            return Err(Refused);
        }
        Ok(())
    }

    fn read_sealed(&self) -> Result<Vec<u8>> {
        self.check()?;
        let mut raw = vec![0; self.record_seal.len as usize];
        self.record.read_exact_at(&mut raw, 0).map_err(|_| Refused)?;
        let mut extra = [0];
        if self.record.read_at(&mut extra, self.record_seal.len).map_err(|_| Refused)? != 0 {
            return Err(Refused);
        }
        let actual: [u8; 32] = Sha256::digest(&raw).into();
        if !bool::from(actual.ct_eq(&self.expected_raw_sha256)) {
            return Err(Refused);
        }
        self.check()?;
        Ok(raw)
    }
}

fn effective_uid() -> u32 {
    // No mutable data or pointer crosses this syscall.
    unsafe { libc::geteuid() }
}

fn checkpoint_filename(id: &str) -> Result<CString> {
    let tail = id.strip_prefix("review_").ok_or(Refused)?;
    if !(24..=160).contains(&tail.len())
        || !tail.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(Refused);
    }
    CString::new(format!("{id}.json")).map_err(|_| Refused)
}

fn protect_fd(file: &File) -> Result<()> {
    let fd = file.as_raw_fd();
    // Each fd was independently handed to this process by the owning caller
    // and is already held by a File. No startup fd number is chosen here.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0 {
        return Err(Refused);
    }
    Ok(())
}

fn read_status_flags(file: &File) -> Result<libc::c_int> {
    let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
    if flags < 0 || flags & libc::O_ACCMODE != libc::O_RDONLY {
        return Err(Refused);
    }
    Ok(flags)
}

fn descriptor_path(file: &File) -> Result<PathBuf> {
    // Read only the kernel link for the already-held directory descriptor.
    // No canonicalization of caller paths, root search, or path-based read.
    let path = fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).map_err(|_| Refused)?;
    let raw = path.as_os_str().as_bytes();
    let tail = raw.strip_prefix(b"/").ok_or(Refused)?;
    if raw.len() >= MAX_PATH || !tail.split(|b| *b == b'/').all(|part| {
        !part.is_empty() && part != b"." && part != b".." &&
            part.iter().all(|b| b.is_ascii_alphanumeric() || matches!(*b, b'.' | b'_' | b'-'))
    }) {
        return Err(Refused);
    }
    Ok(path)
}

fn workspace_key(path: &Path) -> String {
    // The tagged Node writer hashes its realpath as a UTF-8 string. This
    // Linux subset admitted above consists only of unambiguous ASCII bytes.
    let hash = Sha256::digest(path.as_os_str().as_bytes());
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut key = String::with_capacity(32);
    for &b in &hash[..16] {
        key.push(HEX[(b >> 4) as usize] as char);
        key.push(HEX[(b & 15) as usize] as char);
    }
    key
}

fn owned_file_meta(file: &File, uid: u32) -> Result<Metadata> {
    let meta = file.metadata().map_err(|_| Refused)?;
    if meta.uid() != uid || meta.ino() == 0 {
        return Err(Refused);
    }
    Ok(meta)
}

fn workspace_identity(file: &File, uid: u32) -> Result<Identity> {
    let meta = owned_file_meta(file, uid)?;
    if !meta.is_dir() || meta.mode() & 0o7022 != 0 {
        return Err(Refused);
    }
    Ok(Identity::of(&meta))
}

fn directory_seal(file: &File, uid: u32) -> Result<Seal> {
    let meta = owned_file_meta(file, uid)?;
    if !meta.is_dir() || meta.mode() & 0o7777 != 0o700 {
        return Err(Refused);
    }
    Ok(Seal::of(&meta))
}

fn record_seal(file: &File, uid: u32) -> Result<Seal> {
    let meta = owned_file_meta(file, uid)?;
    if !meta.is_file() || meta.mode() & 0o7777 != 0o600 || meta.nlink() != 1
        || !(1..=MAX_RECORD).contains(&meta.len())
    {
        return Err(Refused);
    }
    // This accepts the O_PATH metadata comparison fd, not for record I/O.
    read_status_flags(file)?;
    Ok(Seal::of(&meta))
}

fn open_slot(directory: &File, filename: &CStr) -> Result<File> {
    for _ in 0..4 {
        // `filename` is a valid NUL-terminated single component.
        let fd = unsafe { libc::openat(
            directory.as_raw_fd(), filename.as_ptr(),
            libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        ) };
        if fd >= 0 {
            // Successful openat transfers an independent descriptor.
            return Ok(unsafe { File::from_raw_fd(fd) });
        }
        if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return Err(Refused);
        }
    }
    Err(Refused)
}
