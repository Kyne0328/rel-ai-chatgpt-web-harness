//! Darwin exact regular-file reads. The application supplies the owner-issued
//! root and an already admitted relative label; there is no discovery here.
use std::{
    ffi::{CStr, CString},
    fs::File,
    io::{self, Read},
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::ffi::OsStrExt,
    },
    path::{Component, Path, PathBuf},
};

// Darwin SDK/XNU 11417.101.15 sys/fcntl.h, verified in vn_open_auth.
// libc exposes O_NOFOLLOW_ANY but not O_RESOLVE_BENEATH on this target.
const O_RESOLVE_BENEATH: libc::c_int = 0x0000_1000;
const SF_DATALESS: u32 = 0x4000_0000;
const IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES: libc::c_int = 3;
const IOPOL_SCOPE_THREAD: libc::c_int = 1;
const IOPOL_MATERIALIZE_DATALESS_FILES_OFF: libc::c_int = 1;

// Public Darwin SDK APIs (Apple TN3150); confined to the current thread.
unsafe extern "C" {
    fn getiopolicy_np(kind: libc::c_int, scope: libc::c_int) -> libc::c_int;
    fn setiopolicy_np(kind: libc::c_int, scope: libc::c_int, policy: libc::c_int) -> libc::c_int;
}

pub fn with_resident_macos_io<T>(read: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    fn set(policy: libc::c_int) -> io::Result<()> {
        // SAFETY: no pointers; this public ABI only changes this thread's policy.
        if unsafe {
            setiopolicy_np(
                IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES,
                IOPOL_SCOPE_THREAD,
                policy,
            )
        } == 0
        {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
    struct Restore(Option<libc::c_int>);
    impl Drop for Restore {
        fn drop(&mut self) {
            if let Some(old) = self.0 {
                let _ = set(old);
            }
        }
    }

    // SAFETY: no pointers; gets only the current thread's policy.
    let old = unsafe {
        getiopolicy_np(
            IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES,
            IOPOL_SCOPE_THREAD,
        )
    };
    if old < 0 {
        return Err(io::Error::last_os_error());
    }
    set(IOPOL_MATERIALIZE_DATALESS_FILES_OFF)?;
    let mut restore = Restore(Some(old));
    let result = read();
    set(old)?;
    restore.0 = None;
    result
}

// Darwin rejects O_NOFOLLOW_ANY combined with O_NOFOLLOW (XNU vn_open_auth).
// O_NOFOLLOW_ANY alone rejects symlinks in every component, including the leaf.
const SAFE_FLAGS: libc::c_int =
    libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK | libc::O_NOCTTY;

pub(crate) struct Root {
    path: PathBuf,
    handle: File,
    stamp: libc::stat,
}

fn unavailable() -> io::Error {
    io::Error::other("Not an unchanged ordinary file within the owner grant.")
}

fn kernel_supports_beneath() -> bool {
    let mut sys = MaybeUninit::<libc::utsname>::uninit();
    // SAFETY: uname initializes the supplied output on success.
    if unsafe { libc::uname(sys.as_mut_ptr()) } != 0 {
        return false;
    }
    let sys = unsafe { sys.assume_init() };
    // SAFETY: POSIX uname supplies a terminated release string.
    let release = unsafe { CStr::from_ptr(sys.release.as_ptr()) };
    let Some((major, minor)) = release.to_str().ok().and_then(|s| {
        let mut parts = s.split('.');
        Some((
            parts.next()?.parse::<u32>().ok()?,
            parts.next()?.parse::<u32>().ok()?,
        ))
    }) else {
        return false;
    };
    // macOS 15.4 Darwin 24.4 and newer have the confirmed semantics. Older
    // kernels must not get an open call with a potentially ignored guard.
    (major, minor) >= (24, 4)
}

fn open_at(fd: libc::c_int, path: &CStr, flags: libc::c_int) -> io::Result<File> {
    // SAFETY: path is terminated; fd is retained or AT_FDCWD. Callers only
    // supply fixed read-only flags, never O_CREAT or any write options.
    let opened = unsafe { libc::openat(fd, path.as_ptr(), flags | SAFE_FLAGS) };
    if opened < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: on success the kernel transfers ownership of the new descriptor.
    Ok(unsafe { File::from_raw_fd(opened) })
}

fn stat(file: &File) -> io::Result<libc::stat> {
    let mut result = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: fd is retained and fstat initializes the output on success.
    if unsafe { libc::fstat(file.as_raw_fd(), result.as_mut_ptr()) } == 0 {
        Ok(unsafe { result.assume_init() })
    } else {
        Err(io::Error::last_os_error())
    }
}

fn stat_leaf(parent: &File, leaf: &CStr) -> io::Result<libc::stat> {
    let mut result = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: leaf is a checked single filename, parent is retained, and
    // fstatat initializes the output on success. No file is opened for I/O.
    if unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            leaf.as_ptr(),
            result.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } == 0
    {
        Ok(unsafe { result.assume_init() })
    } else {
        Err(io::Error::last_os_error())
    }
}

fn local_apfs(file: &File) -> io::Result<bool> {
    let mut result = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: fd is retained and fstatfs initializes the output on success.
    if unsafe { libc::fstatfs(file.as_raw_fd(), result.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let fs = unsafe { result.assume_init() };
    // Restrict the initial route to local APFS, whose identities and timestamp
    // resolution match the before/after checks. Other mounts fail closed.
    Ok(fs.f_flags & libc::MNT_LOCAL as u32 != 0
        && fs
            .f_fstypename
            .iter()
            .map(|c| *c as u8)
            .take_while(|c| *c != 0)
            .eq(b"apfs".iter().copied()))
}

fn owner_controlled(st: &libc::stat) -> bool {
    // SAFETY: geteuid is argument-free.
    st.st_uid == unsafe { libc::geteuid() } && st.st_mode & 0o022 == 0
}

fn same_object(a: &libc::stat, b: &libc::stat) -> bool {
    (
        a.st_dev,
        a.st_ino,
        a.st_gen,
        a.st_birthtime,
        a.st_birthtime_nsec,
    ) == (
        b.st_dev,
        b.st_ino,
        b.st_gen,
        b.st_birthtime,
        b.st_birthtime_nsec,
    )
}

fn same_stamp(a: &libc::stat, b: &libc::stat) -> bool {
    same_object(a, b)
        && (
            a.st_mode,
            a.st_uid,
            a.st_gid,
            a.st_nlink,
            a.st_size,
            a.st_flags,
            a.st_mtime,
            a.st_mtime_nsec,
            a.st_ctime,
            a.st_ctime_nsec,
        ) == (
            b.st_mode,
            b.st_uid,
            b.st_gid,
            b.st_nlink,
            b.st_size,
            b.st_flags,
            b.st_mtime,
            b.st_mtime_nsec,
            b.st_ctime,
            b.st_ctime_nsec,
        )
}

fn directory(st: &libc::stat) -> bool {
    st.st_mode & libc::S_IFMT == libc::S_IFDIR
        && st.st_flags & SF_DATALESS == 0
        && owner_controlled(st)
}

pub fn verify_local_macos_directory(file: &File) -> io::Result<()> {
    if directory(&stat(file)?) && local_apfs(file)? {
        Ok(())
    } else {
        Err(unavailable())
    }
}

impl Root {
    pub(crate) fn pin(path: &Path) -> io::Result<Self> {
        with_resident_macos_io(|| Self::pin_resident(path))
    }

    fn pin_resident(path: &Path) -> io::Result<Self> {
        if !kernel_supports_beneath()
            || !path.is_absolute()
            || path.parent().is_none()
            || path.components().any(|part| part == Component::ParentDir)
        {
            return Err(unavailable());
        }
        let name = CString::new(path.as_os_str().as_bytes())?;
        let handle = open_at(libc::AT_FDCWD, &name, libc::O_DIRECTORY)?;
        verify_local_macos_directory(&handle)?;
        let stamp = stat(&handle)?;
        Ok(Self {
            path: path.into(),
            handle,
            stamp,
        })
    }

    fn still_configured(&self) -> io::Result<libc::stat> {
        let current = open_at(
            libc::AT_FDCWD,
            &CString::new(self.path.as_os_str().as_bytes())?,
            libc::O_DIRECTORY,
        )?;
        let now = stat(&current)?;
        let held = stat(&self.handle)?;
        if !same_object(&self.stamp, &now) || !directory(&now) || !same_stamp(&held, &now) {
            return Err(unavailable());
        }
        Ok(held)
    }

    fn parents(&self, labels: &[&str]) -> io::Result<Vec<(File, libc::stat)>> {
        let mut prefix = PathBuf::new();
        let mut parents = Vec::with_capacity(labels.len());
        for label in labels {
            prefix.push(label);
            let name = CString::new(prefix.as_os_str().as_bytes())?;
            let dir = open_at(
                self.handle.as_raw_fd(),
                &name,
                libc::O_DIRECTORY | O_RESOLVE_BENEATH,
            )?;
            let stamp = stat(&dir)?;
            if !directory(&stamp) || stamp.st_dev != self.stamp.st_dev {
                return Err(unavailable());
            }
            parents.push((dir, stamp));
        }
        Ok(parents)
    }

    pub(crate) fn read(&self, label: &str, limit: u64) -> io::Result<Vec<u8>> {
        with_resident_macos_io(|| self.read_resident(label, limit, None).map(|(data, _)| data))
    }

    pub(crate) fn read_prefix(
        &self,
        label: &str,
        limit: u64,
        prefix: usize,
    ) -> io::Result<(Vec<u8>, u64)> {
        with_resident_macos_io(|| self.read_resident(label, limit, Some(prefix)))
    }

    fn read_resident(
        &self,
        label: &str,
        limit: u64,
        prefix: Option<usize>,
    ) -> io::Result<(Vec<u8>, u64)> {
        let parts: Vec<_> = label.split('/').collect();
        let Some((leaf, parents)) = parts.split_last() else {
            return Err(unavailable());
        };
        if parts.len() > 64
            || parts
                .iter()
                .any(|p| p.is_empty() || matches!(*p, "." | ".."))
        {
            return Err(unavailable());
        }
        let leaf = CString::new(*leaf)?;
        let before_root = self.still_configured()?;
        let before_parents = self.parents(parents)?;
        let parent = before_parents
            .last()
            .map(|(f, _)| f)
            .unwrap_or(&self.handle);
        let before = stat_leaf(parent, &leaf)?;
        if before.st_mode & libc::S_IFMT != libc::S_IFREG
            || before.st_flags & SF_DATALESS != 0
            || !owner_controlled(&before)
            || before.st_nlink != 1
            || before.st_dev != self.stamp.st_dev
            || before.st_size < 0
            || before.st_size as u64 > limit
        {
            return Err(unavailable());
        }
        // Open the whole relative label from the retained root, not a
        // possibly relocated descendant. No read before matching the inode.
        let file = open_at(
            self.handle.as_raw_fd(),
            &CString::new(label)?,
            O_RESOLVE_BENEATH,
        )?;
        if !same_stamp(&before, &stat(&file)?) {
            return Err(unavailable());
        }
        let size = before.st_size as u64;
        let wanted = prefix.map_or(size, |p| size.min(p as u64));
        let mut bytes = Vec::with_capacity(wanted as usize);
        // A Snapshot probe does not read the undisclosed tail. Full Read
        // also checks EOF. Both share all the same post-read custody checks.
        let bound = if prefix.is_none() { size + 1 } else { wanted };
        (&file).take(bound).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != wanted
            || !same_stamp(&before, &stat(&file)?)
            || !same_stamp(&before_root, &self.still_configured()?)
        {
            return Err(unavailable());
        }
        let after_parents = self.parents(parents)?;
        for ((old_handle, old_stamp), (_, new_stamp)) in before_parents.iter().zip(&after_parents) {
            if !same_stamp(old_stamp, new_stamp) || !same_stamp(old_stamp, &stat(old_handle)?) {
                return Err(unavailable());
            }
        }
        let current_parent = after_parents.last().map(|(f, _)| f).unwrap_or(&self.handle);
        if !same_stamp(&before, &stat_leaf(current_parent, &leaf)?) {
            return Err(unavailable());
        }
        Ok((bytes, size))
    }
}
