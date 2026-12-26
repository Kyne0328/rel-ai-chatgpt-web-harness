//! Custody of the *running* native AppImage, not an offer to replace it.
//!
//! AppRun execs the mounted desktop. Its /proc/self/exe is therefore not the
//! file a user downloaded. The pinned Type 2 prefix hands down its own file
//! description (1022) alongside its existing mounted directory (1023).
//! Neither an environment string nor a copy with identical bytes suffices.
//! Failure makes the update source unavailable, never the application.
use sha2::{Digest, Sha256, Sha512};
use std::{
    ffi::{CString, OsStr},
    fs::{self, File, Metadata},
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{FileExt, MetadataExt},
        },
    },
    path::{Component, Path, PathBuf},
    sync::Mutex,
};

const IMAGE: i32 = 1022;
const MOUNT: i32 = 1023;
const MAX_IMAGE_BYTES: u64 = 1024 * 1024 * 1024;
const LOCK: &str = include_str!("../../../vendor/appimage/runtime-x86_64.json");

fn rejected() -> io::Error {
    io::Error::other("running AppImage update source unavailable")
}

fn require(valid: bool) -> io::Result<()> {
    if valid { Ok(()) } else { Err(rejected()) }
}

fn id(m: &Metadata) -> (u64, u64) {
    (m.dev(), m.ino())
}

fn same_file(a: &Metadata, b: &Metadata) -> bool {
    id(a) == id(b)
        && a.uid() == b.uid()
        && a.mode() == b.mode()
        && a.nlink() == b.nlink()
        && a.len() == b.len()
        && (a.ctime(), a.ctime_nsec()) == (b.ctime(), b.ctime_nsec())
        && (a.mtime(), a.mtime_nsec()) == (b.mtime(), b.mtime_nsec())
}

// Set before plugin or service initialization. Only the Type 2 descriptor
// reserved for this ABI is affected, not the upstream mount/keepalive fds.
pub(super) fn restrict_inheritance() {
    // SAFETY: F_SETFD is a scalar operation; a missing descriptor is harmless.
    unsafe {
        libc::fcntl(IMAGE, libc::F_SETFD, libc::FD_CLOEXEC);
    }
}

fn beneath(parent: &File, name: &OsStr, directory: bool) -> io::Result<File> {
    let name = CString::new(name.as_bytes())?;
    // Inspect names without opening a substituted device or stream.
    let flags = libc::O_PATH
        | libc::O_NOFOLLOW
        | libc::O_CLOEXEC
        | if directory { libc::O_DIRECTORY } else { 0 };
    // SAFETY: name has a terminating NUL, parent is borrowed and live. No
    // O_CREAT. The successful result is a new, exclusively owned descriptor.
    unsafe {
        let fd = libc::openat(parent.as_raw_fd(), name.as_ptr(), flags);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(File::from_raw_fd(fd))
    }
}

fn directory(path: &Path) -> io::Result<File> {
    let mut components = path.components();
    require(components.next() == Some(Component::RootDir))?;
    let mut parent = File::open("/")?;
    for component in components {
        let Component::Normal(name) = component else {
            return Err(rejected());
        };
        parent = beneath(&parent, name, true)?;
    }
    let m = parent.metadata()?;
    // A shared/read-only parent is not a private update slot. Its contents
    // remain launchable, but do not become a replacement target.
    // SAFETY: geteuid takes no arguments.
    require(m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o322 == 0o300)?;
    // Respect a read-only mount, effective credentials and access ACLs in
    // addition to the mode. No temporary probe file or write is needed.
    // SAFETY: parent is held, and "." is a fixed NUL-terminated name.
    require(
        unsafe {
            libc::faccessat(
                parent.as_raw_fd(),
                c".".as_ptr(),
                libc::W_OK | libc::X_OK,
                libc::AT_EACCESS,
            )
        } == 0,
    )?;
    Ok(parent)
}

fn roots_match(mount: &Path) -> io::Result<[u64; 4]> {
    let actual = fs::symlink_metadata(mount)?;
    require(actual.is_dir() && id(&actual) == id(&fs::metadata("/proc/self/fd/1023")?))?;
    let mut v = [0u64; 4];
    // SAFETY: the xattr name is NUL-terminated. The result buffer is writable
    // for exactly the stated length. The Linux amd64 ABI uses four LE words.
    let n = unsafe {
        libc::fgetxattr(
            MOUNT,
            c"user.relai.running-image-v1".as_ptr(),
            v.as_mut_ptr().cast(),
            size_of_val(&v),
        )
    };
    require(n == size_of_val(&v) as isize)?;
    Ok(v.map(u64::from_le))
}

fn mount_id() -> io::Result<u32> {
    let data = fs::read_to_string("/proc/self/fdinfo/1023")?;
    let mut values = data
        .lines()
        .filter_map(|line| line.strip_prefix("mnt_id:\t"));
    let id = values
        .next()
        .and_then(|v| v.parse().ok())
        .filter(|&id| id > 0)
        .ok_or_else(rejected)?;
    require(values.next().is_none())?;
    Ok(id)
}

/// Capture the daemon's kernel process identity, not just a reusable pid.
/// Retaining the pidfd neither holds the mount open nor keeps the task alive.
fn open_daemon(pid: u64) -> io::Result<File> {
    // SAFETY: arguments are scalar, pid was range-checked by launched_file.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as i32, 0u32) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the successful syscall returns a new owned CLOEXEC descriptor.
    Ok(unsafe { File::from_raw_fd(fd as i32) })
}

fn daemon_live(daemon: &File) -> io::Result<()> {
    let mut poll = libc::pollfd {
        fd: daemon.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: the pointer names one initialized writable descriptor record.
    require(unsafe { libc::poll(&mut poll, 1, 0) } == 0)
}

fn launched_file(mount: &Path) -> io::Result<(File, u64)> {
    let [launcher, daemon, device, inode] = roots_match(mount)?;
    require(
        launcher == u64::from(std::process::id())
            && daemon > 1
            && daemon <= i32::MAX as u64
            && daemon != launcher,
    )?;
    // SAFETY: these are non-mutating scalar queries on the inherited fd.
    let (owner, flags, fdflags) = unsafe {
        (
            libc::fcntl(IMAGE, libc::F_GETOWN),
            libc::fcntl(IMAGE, libc::F_GETFL),
            libc::fcntl(IMAGE, libc::F_GETFD),
        )
    };
    require(
        owner == daemon as i32
            && flags >= 0
            && flags & (libc::O_ACCMODE | libc::O_PATH) == libc::O_RDONLY
            && fdflags == libc::FD_CLOEXEC,
    )?;
    let inherited = fs::metadata("/proc/self/fd/1022")?;
    require(inherited.is_file() && id(&inherited) == (device, inode))?;
    // The kernel's executable reference and the daemon's actual SquashFS
    // backing file must agree with the file inherited across AppRun.
    require(same_file(
        &inherited,
        &fs::metadata(format!("/proc/{daemon}/exe"))?,
    ))?;
    let file = File::open("/proc/self/fd/1022")?;
    require(same_file(&inherited, &file.metadata()?))?;
    Ok((file, daemon))
}

fn fingerprint(file: &File, len: u64, prefix_len: u64, prefix_sha: &str) -> io::Result<[u8; 64]> {
    require(prefix_len > 0 && prefix_len < len && len <= MAX_IMAGE_BYTES)?;
    let mut runtime = Sha256::new();
    let mut archive = Sha512::new();
    let mut buf = [0u8; 65536];
    let mut pos = 0u64;
    while pos < len {
        let end = if pos < prefix_len { prefix_len } else { len };
        let n = (end - pos).min(buf.len() as u64) as usize;
        file.read_exact_at(&mut buf[..n], pos)?;
        if pos < prefix_len {
            runtime.update(&buf[..n]);
            if pos + n as u64 == prefix_len {
                require(format!("{:x}", runtime.finalize_reset()) == prefix_sha)?;
            }
        }
        archive.update(&buf[..n]);
        pos += n as u64;
    }
    Ok(archive.finalize().into())
}

struct Slot {
    file: File,
    parent: File,
    path: PathBuf,
    original: Metadata,
    prefix_len: u64,
    prefix_sha: String,
    sha512: [u8; 64],
}

impl Slot {
    fn hold(file: File, prefix_len: u64, prefix_sha: &str) -> io::Result<Self> {
        let original = file.metadata()?;
        // SAFETY: geteuid takes no arguments.
        require(
            original.is_file()
                && original.nlink() == 1
                && original.uid() == unsafe { libc::geteuid() }
                && original.mode() & 0o6122 == 0o100,
        )?;
        let path = fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
        let parent = directory(path.parent().ok_or_else(rejected)?)?;
        require(original.dev() == parent.metadata()?.dev())?;
        let sha512 = fingerprint(&file, original.len(), prefix_len, prefix_sha)?;
        let source = Self {
            file,
            parent,
            path,
            original,
            prefix_len,
            prefix_sha: prefix_sha.to_owned(),
            sha512,
        };
        source.check_name()?;
        Ok(source)
    }

    fn check_name(&self) -> io::Result<()> {
        let current = directory(self.path.parent().ok_or_else(rejected)?)?;
        require(id(&current.metadata()?) == id(&self.parent.metadata()?))?;
        let name = self.path.file_name().ok_or_else(rejected)?;
        let named = beneath(&self.parent, name, false)?;
        require(
            same_file(&self.original, &named.metadata()?)
                && same_file(&self.original, &self.file.metadata()?),
        )
    }

    fn recheck(&self) -> io::Result<()> {
        self.check_name()?;
        require(
            fingerprint(
                &self.file,
                self.original.len(),
                self.prefix_len,
                &self.prefix_sha,
            )? == self.sha512,
        )?;
        self.check_name()
    }
}

/// The running desktop holds this directly. No renderer or child can supply
/// a replacement path, digest or mount identity.
pub(super) struct RunningImage(Mutex<Option<ImageCustody>>);

struct ImageCustody {
    source: Slot,
    mount: PathBuf,
    mount_id: u32,
    daemon: File,
    daemon_pid: u64,
}

impl RunningImage {
    /// Called only after installed_resource_root has checked the fixed
    /// mount labels, executable ancestry, read-only flag and no submounts.
    pub(super) fn capture(resources: &Path) -> io::Result<Self> {
        let mount = resources
            .ancestors()
            .nth(4)
            .ok_or_else(rejected)?
            .to_owned();
        require(mount.join("usr/libexec/rel-ai-mcp-launcher/resources") == resources)?;
        let mount_id = mount_id()?;
        let (file, daemon_pid) = launched_file(&mount)?;
        let daemon = open_daemon(daemon_pid)?;
        let lock: serde_json::Value = serde_json::from_str(LOCK)?;
        let source = Slot::hold(
            file,
            lock["size"].as_u64().ok_or_else(rejected)?,
            lock["sha256"].as_str().ok_or_else(rejected)?,
        )?;
        let custody = ImageCustody {
            source,
            mount,
            mount_id,
            daemon,
            daemon_pid,
        };
        custody.verify_launch()?;
        custody.source.check_name()?;
        Ok(Self(Mutex::new(Some(custody))))
    }

    /// Burn the owner attempt even when shutdown or any pin check fails.
    /// The daemon and mount are live here; this is not an install lease.
    pub(super) fn finish_once(&self, clean: bool) -> io::Result<()> {
        let custody = self
            .0
            .lock()
            .map_err(|_| rejected())?
            .take()
            .ok_or_else(rejected)?;
        require(clean)?;
        custody.source.recheck()?;
        custody.verify_launch()?;
        custody.source.check_name()
    }
}

impl ImageCustody {
    fn verify_launch(&self) -> io::Result<()> {
        require(self.mount_id == mount_id()?)?;
        let (file, pid) = launched_file(&self.mount)?;
        require(pid == self.daemon_pid && same_file(&self.source.original, &file.metadata()?))?;
        daemon_live(&self.daemon)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    const DATA: &[u8] = b"runtime-and-payload-plus-map";

    fn private(name: &str) -> (tempfile::TempDir, PathBuf) {
        let home = tempfile::tempdir().unwrap();
        fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let path = home.path().join(name);
        write(&path);
        (home, path)
    }

    fn write(path: &Path) {
        fs::write(path, DATA).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn hold(path: &Path) -> io::Result<Slot> {
        Slot::hold(
            File::open(path)?,
            7,
            &format!("{:x}", Sha256::digest(b"runtime")),
        )
    }

    #[test]
    fn versioned_and_user_renamed_slots_keep_the_entire_file() {
        for name in ["Rel.AI-MCP-1.3.0-linux-x64.AppImage", "my desktop.AppImage"] {
            let (_home, path) = private(name);
            let slot = hold(&path).unwrap();
            assert_eq!(slot.sha512, <[u8; 64]>::from(Sha512::digest(DATA)));
            slot.recheck().unwrap();
            assert!(Slot::hold(File::open(&path).unwrap(), 7, "wrong").is_err());
        }
    }

    #[test]
    fn identical_substitute_at_the_same_name_is_not_the_running_image() {
        let (home, path) = private("renamed.AppImage");
        let slot = hold(&path).unwrap();
        let other = home.path().join("candidate");
        write(&other);
        fs::rename(&other, &path).unwrap();
        assert_eq!(fs::read(&path).unwrap(), DATA);
        assert_ne!(
            id(&slot.file.metadata().unwrap()),
            id(&path.metadata().unwrap())
        );
        assert!(slot.recheck().is_err());
        assert_eq!(fs::read(&path).unwrap(), DATA);
    }

    #[test]
    fn reject_rebound_parent_even_when_it_resolves_to_the_same_file() {
        let (home, path) = private("image");
        let folder = home.path().join("private");
        fs::create_dir(&folder).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
        fs::rename(&path, folder.join("image")).unwrap();
        let slot = hold(&folder.join("image")).unwrap();
        let moved = home.path().join("moved");
        fs::rename(&folder, &moved).unwrap();
        symlink(&moved, &folder).unwrap();
        assert_eq!(
            id(&slot.file.metadata().unwrap()),
            id(&folder.join("image").metadata().unwrap())
        );
        assert!(slot.recheck().is_err());
    }

    #[test]
    fn digest_recheck_covers_the_last_byte_independently_of_metadata() {
        let (_home, path) = private("changed");
        let mut slot = hold(&path).unwrap();
        let mut data = DATA.to_vec();
        *data.last_mut().unwrap() ^= 1;
        fs::write(&path, data).unwrap();
        slot.original = slot.file.metadata().unwrap();
        slot.check_name().unwrap();
        assert!(slot.recheck().is_err());
    }

    #[test]
    fn unclean_shutdown_burns_the_original_source_once() {
        let (_home, path) = private("not-rechecked.AppImage");
        let daemon_pid = u64::from(std::process::id());
        let original = RunningImage(Mutex::new(Some(ImageCustody {
            source: hold(&path).unwrap(),
            mount: path,
            mount_id: 1,
            daemon: open_daemon(daemon_pid).unwrap(),
            daemon_pid,
        })));
        assert!(original.finish_once(false).is_err());
        assert!(original.0.lock().unwrap().is_none());
        assert!(original.finish_once(true).is_err());
    }

    #[test]
    fn exact_daemon_pidfd_loses_live_authority_on_exit() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("60")
            .spawn()
            .unwrap();
        let fd = open_daemon(u64::from(child.id())).unwrap();
        daemon_live(&fd).unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(daemon_live(&fd).is_err());
    }

    #[test]
    fn foreign_writes_or_additional_link_revoke_the_slot() {
        let (home, path) = private("test");
        let slot = hold(&path).unwrap();
        fs::hard_link(&path, home.path().join("also")).unwrap();
        assert!(hold(&path).is_err());
        assert!(slot.recheck().is_err());
        let (home, path) = private("test");
        let slot = hold(&path).unwrap();
        fs::set_permissions(home.path(), fs::Permissions::from_mode(0o770)).unwrap();
        assert!(slot.recheck().is_err());
        assert!(hold(&path).is_err());
        fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(path.clone(), fs::Permissions::from_mode(0o770)).unwrap();
        assert!(hold(&path).is_err());
    }
}
