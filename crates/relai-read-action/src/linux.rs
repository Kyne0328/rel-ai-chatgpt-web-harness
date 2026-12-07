use super::MAX_BYTES;
use std::{
    ffi::CString,
    fs::{self, File},
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::Path,
};

#[repr(C)]
struct OpenHow {
    flags: u64,
    mode: u64,
    resolve: u64,
}
const NO_XDEV: u64 = 0x01;
const NO_SYMLINKS: u64 = 0x04;
const BENEATH: u64 = 0x08;

fn open_at(dir: libc::c_int, path: &[u8], flags: libc::c_int, resolve: u64) -> io::Result<File> {
    let path = CString::new(path)?;
    let how = OpenHow {
        flags: flags as u64,
        mode: 0,
        resolve,
    };
    // Linux returns a fresh, owned fd on success. No weak fallback if openat2 is unavailable.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            dir,
            path.as_ptr(),
            &how,
            std::mem::size_of::<OpenHow>(),
        )
    };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { File::from_raw_fd(fd as libc::c_int) })
    }
}

pub fn pin(root: &Path) -> io::Result<File> {
    open_at(
        libc::AT_FDCWD,
        root.as_os_str().as_bytes(),
        libc::O_PATH | libc::O_CLOEXEC | libc::O_DIRECTORY,
        NO_SYMLINKS,
    )
}

fn stable(m: &fs::Metadata) -> (u64, u64, u64, u64, i64, i64, i64, i64) {
    (
        m.dev(),
        m.ino(),
        m.nlink(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    )
}

pub fn read(root: &File, path: &str) -> io::Result<Vec<u8>> {
    read_bounded(root, path, MAX_BYTES)
}

pub fn read_bounded(root: &File, path: &str, limit: u64) -> io::Result<Vec<u8>> {
    let limit = limit.min(MAX_BYTES);
    with_stable_read(root, path, limit, |reader, len| {
        let mut out = Vec::with_capacity(len as usize);
        reader.read_to_end(&mut out)?;
        if out.len() as u64 != len {
            return Err(unstable());
        }
        Ok(out)
    })
}

fn unstable() -> io::Error {
    io::Error::other("not a stable regular file within the grant limits")
}

pub(crate) fn stable_manifest_length(root: &File, path: &str) -> io::Result<u64> {
    // Same exact path pin, regular file, single link and openability
    // checks as with_stable_read, without a byte-consumption callback.
    let fd = open_at(
        root.as_raw_fd(),
        path.as_bytes(),
        libc::O_PATH | libc::O_CLOEXEC,
        NO_XDEV | NO_SYMLINKS | BENEATH,
    )?;
    let before = fd.metadata()?;
    if !before.is_file() || before.nlink() != 1 {
        return Err(unstable());
    }
    let file = File::open(format!("/proc/self/fd/{}", fd.as_raw_fd()))?;
    if stable(&before) != stable(&file.metadata()?) {
        return Err(unstable());
    }
    Ok(before.len())
}

pub fn with_stable_read<T>(
    root: &File,
    path: &str,
    limit: u64,
    consume: impl FnOnce(&mut dyn Read, u64) -> io::Result<T>,
) -> io::Result<T> {
    let limit = limit.min(2 * 1024 * 1024);
    // Inspect without opening the underlying device, FIFO or socket for I/O.
    let fd = open_at(
        root.as_raw_fd(),
        path.as_bytes(),
        libc::O_PATH | libc::O_CLOEXEC,
        NO_XDEV | NO_SYMLINKS | BENEATH,
    )?;
    let before = fd.metadata()?;
    if !before.is_file() || before.nlink() != 1 || before.len() > limit {
        return Err(unstable());
    }
    let file = File::open(format!("/proc/self/fd/{}", fd.as_raw_fd()))?;
    if stable(&before) != stable(&file.metadata()?) {
        return Err(unstable());
    }
    let out = consume(&mut (&file).take(limit + 1), before.len())?;
    if stable(&before) != stable(&file.metadata()?) {
        return Err(unstable());
    }
    Ok(out)
}

pub(crate) fn open_directory(root: &File, path: &str) -> io::Result<File> {
    open_at(
        root.as_raw_fd(),
        path.as_bytes(),
        libc::O_RDONLY | libc::O_CLOEXEC | libc::O_DIRECTORY,
        NO_XDEV | NO_SYMLINKS | BENEATH,
    )
}

pub(crate) fn directory_stamp(dir: &File) -> io::Result<impl Eq + use<>> {
    Ok(stable(&dir.metadata()?))
}

pub(crate) fn probe_regular(root: &File, path: &str, sniff: bool) -> io::Result<bool> {
    let fd = open_at(
        root.as_raw_fd(),
        path.as_bytes(),
        libc::O_PATH | libc::O_CLOEXEC,
        NO_XDEV | NO_SYMLINKS | BENEATH,
    )?;
    let before = fd.metadata()?;
    if !before.is_file() || before.nlink() != 1 {
        return Err(unstable());
    }
    if !sniff {
        return Ok(false);
    }
    let file = File::open(format!("/proc/self/fd/{}", fd.as_raw_fd()))?;
    let mut chunk = Vec::with_capacity(8000);
    (&file).take(8000).read_to_end(&mut chunk)?;
    if stable(&before) != stable(&file.metadata()?) {
        return Err(unstable());
    }
    Ok(chunk.contains(&0))
}
