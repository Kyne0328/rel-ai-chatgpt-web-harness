use super::{MAX_BYTES, directory_walk::PrivateDirectory};
use std::{
    collections::{BTreeSet, VecDeque},
    ffi::{CString, OsString},
    fs::{self, File},
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::MetadataExt,
        },
    },
    path::{Component, Path, PathBuf},
};

#[repr(C)]
struct OpenHow {
    flags: u64,
    mode: u64,
    resolve: u64,
}
const NO_XDEV: u64 = 0x01;
const NO_MAGICLINKS: u64 = 0x02;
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

pub(super) fn pin_reveal_entry(root: &File, relative: &Path) -> io::Result<File> {
    open_at(
        root.as_raw_fd(),
        relative.as_os_str().as_bytes(),
        libc::O_PATH | libc::O_CLOEXEC,
        BENEATH | NO_MAGICLINKS | NO_SYMLINKS | NO_XDEV,
    )
}

type FileStamp = (u64, u64, u64, u64, i64, i64, i64, i64);

fn stable(m: &fs::Metadata) -> FileStamp {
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

/// Snapshot needs a bounded prefix or tail, even for longer files. Pin
/// the named regular leaf first, just like the ordinary descriptor reader.
pub(crate) fn snapshot_file(path: &Path) -> io::Result<File> {
    let fd = open_at(
        libc::AT_FDCWD,
        path.as_os_str().as_bytes(),
        libc::O_PATH | libc::O_CLOEXEC,
        NO_SYMLINKS | NO_MAGICLINKS,
    )?;
    let before = fd.metadata()?;
    if !before.is_file() || before.nlink() != 1 {
        return Err(unstable());
    }
    let file = File::open(format!("/proc/self/fd/{}", fd.as_raw_fd()))?;
    if stable(&before) != stable(&file.metadata()?) {
        return Err(unstable());
    }
    Ok(file)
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

/// Only a digest and ordinary stat fields, never file contents, can leave
/// this function. Pin before reading so a link, FIFO or device cannot be
/// opened for I/O. Limit the stream to the observed length and reject churn.
pub(crate) fn tidy_candidate(root: &File, path: &str) -> Result<(String, u64, i64, i64), &'static str> {
    use sha2::{Digest, Sha256};
    const FAILURE: &str = "file unavailable";
    let pin = || {
        open_at(
            root.as_raw_fd(),
            path.as_bytes(),
            libc::O_PATH | libc::O_CLOEXEC,
            NO_XDEV | NO_SYMLINKS | BENEATH,
        )
    };
    let fd = pin().map_err(|err| if err.kind() == io::ErrorKind::NotFound { "missing" } else { FAILURE })?;
    let before = fd.metadata().map_err(|_| FAILURE)?;
    if !before.is_file() {
        return Err("not a file");
    }
    if before.nlink() != 1 || before.uid() != relai_config_domain::storage::owner() {
        return Err(FAILURE);
    }
    let file = File::open(format!("/proc/self/fd/{}", fd.as_raw_fd())).map_err(|_| FAILURE)?;
    let stamp=stable(&before);
    if stable(&file.metadata().map_err(|_| FAILURE)?) != stamp {
        return Err(FAILURE);
    }
    let mut hash = Sha256::new();
    let mut bytes = (&file).take(before.len().checked_add(1).ok_or(FAILURE)?);
    let mut chunk = [0u8; 32 * 1024];
    loop {
        let used = bytes.read(&mut chunk).map_err(|_| FAILURE)?;
        if used == 0 { break; }
        hash.update(&chunk[..used]);
    }
    if bytes.limit() != 1
        || stable(&file.metadata().map_err(|_| FAILURE)?) != stamp
        || stable(&pin().and_then(|f| f.metadata()).map_err(|_| FAILURE)?) != stamp
    {
        return Err(FAILURE);
    }
    // Preserve the signed timespec from the same rechecked descriptor.
    // Rounding it here would lose the stock Node Stats date semantics.
    Ok((format!("{:x}", hash.finalize()), before.len(), before.mtime(), before.mtime_nsec()))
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

/// Owner-supplied facts, never a request-selected root or redirect target.
/// Only an explicit configured selector may use them.
#[derive(Clone, Copy)]
pub(super) struct ConfiguredAliases<'a> {
    pub(super) raw_source: &'a Path,
    pub(super) physical_source: &'a Path,
    pub(super) profile: &'a Path,
    pub(super) private_paths: &'a [PathBuf],
}

/// Workspace entries remain on the held source mount. The direct local
/// caller supplies its independently checked physical selector as before.
#[derive(Clone, Copy)]
pub(super) enum EntryAccess<'a> {
    Workspace(Option<ConfiguredAliases<'a>>),
    WorkspaceArtifact(Option<ConfiguredAliases<'a>>),
    BrowserUpload(Option<ConfiguredAliases<'a>>),
    DirectLocal,
}

fn ordinary_filesystem(fd: &File) -> bool {
    let system = [
        libc::PROC_SUPER_MAGIC as u32,
        libc::SYSFS_MAGIC as u32,
        libc::CGROUP_SUPER_MAGIC as u32,
        libc::CGROUP2_SUPER_MAGIC as u32,
        libc::DEVPTS_SUPER_MAGIC as u32,
        libc::SECURITYFS_MAGIC as u32,
        libc::DEBUGFS_MAGIC as u32,
        libc::TRACEFS_MAGIC as u32,
        libc::BPF_FS_MAGIC as u32,
        libc::SELINUX_MAGIC as u32,
    ];
    rustix::fs::fstatfs(fd).is_ok_and(|mount| !system.contains(&(mount.f_type as u32)))
}

const ENTRY_UNAVAILABLE: &str = "File unavailable.";

pub(super) fn observe_configured_entry<T>(
    root: &File,
    path: &str,
    access: EntryAccess<'_>,
    consume: impl FnOnce(&File, &fs::Metadata, Option<PrivateDirectory<'_>>) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    let direct = matches!(access, EntryAccess::DirectLocal);
    let resolve = BENEATH | NO_MAGICLINKS | NO_SYMLINKS | if direct { 0 } else { NO_XDEV };
    let pin = || {
        open_at(
            root.as_raw_fd(),
            path.as_bytes(),
            libc::O_PATH | libc::O_CLOEXEC,
            resolve,
        )
    };
    match pin() {
        Ok(held) => {
            if direct && !ordinary_filesystem(&held) {
                return Err("Path touches a blocked sensitive path.");
            }
            observe_held_entry(held, false, pin, |file, info| consume(file, info, None))
        }
        Err(error) if error.raw_os_error() == Some(libc::ELOOP) => {
            let (scope, allow_directory, upload) = match access {
                EntryAccess::Workspace(Some(scope)) => (scope, true, false),
                EntryAccess::WorkspaceArtifact(Some(scope)) => (scope, false, false),
                EntryAccess::BrowserUpload(Some(scope)) => (scope, false, true),
                _ => return Err(ENTRY_UNAVAILABLE),
            };
            let alias = || pin_configured_alias(root, path, scope, allow_directory, upload);
            let ResolvedAlias {
                held,
                relative,
                links,
                directory_policy,
            } = alias().map_err(|_| ENTRY_UNAVAILABLE)?;
            let bases = directory_policy.as_ref().map(|_| {
                [
                    scope.raw_source.join(path),
                    scope.physical_source.join(path),
                    scope.raw_source.join(&relative),
                    scope.physical_source.join(&relative),
                ]
            });
            let paths = bases
                .as_ref()
                .map(|bases| bases.each_ref().map(PathBuf::as_path));
            let private = directory_policy
                .as_ref()
                .zip(paths.as_ref())
                .map(|(protected, bases)| PrivateDirectory { bases, protected });
            observe_held_entry(
                held,
                true,
                || {
                    let current = alias()?;
                    if current.relative != relative
                        || current.links != links
                        || current.directory_policy != directory_policy
                    {
                        return Err(unstable());
                    }
                    Ok(current.held)
                },
                |file, info| consume(file, info, private),
            )
        }
        // Distinguish only a missing ordinary selection under this held
        // configured root. Linked, blocked, and unstable targets must keep
        // the generic refusal rather than reveal a resolved path's state.
        Err(error)
            if matches!(access, EntryAccess::Workspace(_))
                && error.raw_os_error() == Some(libc::ENOENT) =>
        {
            Err("File not found.")
        }
        Err(_) => Err(ENTRY_UNAVAILABLE),
    }
}

fn observe_held_entry<T>(
    held: File,
    aliased: bool,
    pin: impl FnOnce() -> io::Result<File>,
    consume: impl FnOnce(&File, &fs::Metadata) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    let before = held.metadata().map_err(|_| ENTRY_UNAVAILABLE)?;
    if !before.is_file() && !before.is_dir() {
        return Err("not a file or directory");
    }
    if before.is_file() && before.nlink() != 1 {
        return Err(ENTRY_UNAVAILABLE);
    }
    let file =
        File::open(format!("/proc/self/fd/{}", held.as_raw_fd())).map_err(|_| ENTRY_UNAVAILABLE)?;
    if stable(&file.metadata().map_err(|_| ENTRY_UNAVAILABLE)?) != stable(&before) {
        return Err(ENTRY_UNAVAILABLE);
    }
    let result = consume(&file, &before);
    if !aliased && result.is_err() {
        return result;
    }
    // An in-flight alias change must not even expose a potentially stale
    // artifact-claim rejection for a target no longer authorized.
    let current = pin()
        .and_then(|f| f.metadata())
        .map_err(|_| ENTRY_UNAVAILABLE)?;
    if stable(&current) != stable(&before)
        || stable(&file.metadata().map_err(|_| ENTRY_UNAVAILABLE)?) != stable(&before)
    {
        return Err("File changed while reading; retry for a consistent snapshot.");
    }
    result
}

#[derive(PartialEq, Eq)]
struct LinkStamp {
    relative: PathBuf,
    target: OsString,
    inode: FileStamp,
}

struct ResolvedAlias {
    held: File,
    relative: PathBuf,
    links: Vec<LinkStamp>,
    directory_policy: Option<BTreeSet<PathBuf>>,
}

enum AliasStep {
    Name(OsString),
    Parent,
    Directory,
}

fn alias_steps(path: &Path) -> io::Result<VecDeque<AliasStep>> {
    path.components()
        .map(|part| match part {
            Component::Normal(name) => Ok(AliasStep::Name(name.to_owned())),
            Component::ParentDir => Ok(AliasStep::Parent),
            Component::CurDir => Ok(AliasStep::Directory),
            _ => Err(unstable()),
        })
        .collect()
}

fn pinned_link_target(link: &File) -> io::Result<PathBuf> {
    let mut bytes = [0u8; 4096];
    // SAFETY: Linux readlinkat on the already-held O_PATH symlink with
    // empty pathname resolves no name. The buffer is valid for all writes.
    let length = unsafe {
        libc::readlinkat(
            link.as_raw_fd(),
            c"".as_ptr(),
            bytes.as_mut_ptr().cast(),
            bytes.len(),
        )
    };
    if length < 0 {
        return Err(io::Error::last_os_error());
    }
    let length = length as usize;
    if length == 0 || length >= bytes.len() {
        return Err(unstable());
    }
    Ok(PathBuf::from(OsString::from_vec(bytes[..length].to_vec())))
}

fn pin_configured_alias(
    root: &File,
    logical: &str,
    scope: ConfiguredAliases<'_>,
    allow_directory: bool,
    upload: bool,
) -> io::Result<ResolvedAlias> {
    use crate::configured::{blocked, protected_paths, upload_private};
    const MAX_STEPS: usize = 512;
    const MAX_LINKS: usize = 40;
    // Recompute the actual private name/target set on each observation.
    // Only these trusted host paths, never a requested alias, are canonicalized.
    let protected =
        protected_paths(scope.profile, scope.private_paths).map_err(io::Error::other)?;
    let allowed = |relative: &Path| {
        let blocks = if upload { upload_private } else { blocked };
        !blocks(&scope.raw_source.join(relative), &protected)
            && !blocks(&scope.physical_source.join(relative), &protected)
    };
    if !allowed(Path::new(logical)) {
        return Err(unstable());
    }

    let mut todo = alias_steps(Path::new(logical))?;
    let mut here = PathBuf::new();
    let mut links = Vec::new();
    let mut selected = None;
    for step_index in 0..=MAX_STEPS {
        let Some(step) = todo.pop_front() else {
            // A target ending at its parent, at '.', or at an absolute
            // selected-source root is a directory, never an artifact.
            if !allow_directory || links.is_empty() || !allowed(&here) {
                return Err(unstable());
            }
            let path = if here.as_os_str().is_empty() {
                Path::new(".")
            } else {
                &here
            };
            let held = open_at(
                root.as_raw_fd(),
                path.as_os_str().as_bytes(),
                libc::O_PATH | libc::O_CLOEXEC | libc::O_DIRECTORY,
                BENEATH | NO_MAGICLINKS | NO_SYMLINKS | NO_XDEV,
            )?;
            selected = Some((held, here));
            break;
        };
        if step_index == MAX_STEPS {
            return Err(unstable());
        }
        let name = match step {
            AliasStep::Name(name) => name,
            AliasStep::Directory => continue,
            AliasStep::Parent if here.pop() => continue,
            AliasStep::Parent => return Err(unstable()),
        };
        let candidate = here.join(name);
        if !allowed(&candidate) {
            return Err(unstable());
        }
        // The final symlink entry itself may be pinned but never followed by
        // the kernel. Every ancestor is still same-mount and no-follow.
        let held = open_at(
            root.as_raw_fd(),
            candidate.as_os_str().as_bytes(),
            libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            BENEATH | NO_MAGICLINKS | NO_SYMLINKS | NO_XDEV,
        )?;
        let info = held.metadata()?;
        if info.file_type().is_symlink() {
            if links.len() == MAX_LINKS {
                return Err(unstable());
            }
            let target = pinned_link_target(&held)?;
            let mut ahead = if target.is_absolute() {
                // BENEATH intentionally refuses all absolute kernel link
                // traversal. Accept only this already-held source prefix;
                // then resolve its remaining components under the same fd.
                let relative = target
                    .strip_prefix(scope.physical_source)
                    .or_else(|_| target.strip_prefix(scope.raw_source))
                    .map_err(|_| unstable())?;
                here.clear();
                alias_steps(relative)?
            } else {
                alias_steps(&target)?
            };
            // Components omits trailing slash and /. — both require a
            // directory even when normalization names an ordinary file.
            let spelling = target.as_os_str().as_bytes();
            if spelling.ends_with(b"/") || spelling.ends_with(b"/.") {
                ahead.push_back(AliasStep::Directory);
            }
            if ahead.len() + todo.len() > MAX_STEPS {
                return Err(unstable());
            }
            ahead.append(&mut todo);
            todo = ahead;
            links.push(LinkStamp {
                relative: candidate,
                target: target.into_os_string(),
                inode: stable(&info),
            });
        } else if todo.is_empty() {
            selected = Some((held, candidate));
            break;
        } else if info.is_dir() {
            here = candidate;
        } else {
            return Err(unstable());
        }
    }
    let (held, relative) = selected.ok_or_else(unstable)?;
    let info = held.metadata()?;
    let directory = allow_directory && info.is_dir();
    if links.is_empty() || !(directory || info.is_file() && info.nlink() == 1) {
        return Err(unstable());
    }
    Ok(ResolvedAlias {
        held,
        relative,
        links,
        // A newly private descendant or policy file must invalidate the
        // entire observed listing, even when the directory inode is stable.
        directory_policy: directory.then_some(protected),
    })
}

/// Keep the private profile, shelf, and exact regular log pinned across the
/// byte read. Only the content callback is shared with the Read projection.
pub(crate) fn observe_private_spill<T>(
    profile: &File,
    owner_hex: &str,
    reference: &str,
    consume: impl FnOnce(&File, u64) -> io::Result<T>,
) -> io::Result<T> {
    observe_private_record(profile, owner_hex, reference, Shelf::Output, consume)
}

/// A checkpoint key is derived from the authorized physical workspace by the
/// owner. No caller can choose a store, relative path, root, or alternate fd.
/// The successful projection is returned only after every pin is rechecked.
pub fn with_review_checkpoint<T>(
    profile: &File,
    workspace_key: &str,
    checkpoint_id: &str,
    project: impl FnOnce(&[u8]) -> T,
) -> io::Result<T> {
    if !checkpoint_id.strip_prefix("review_").is_some_and(|s| (24..=160).contains(&s.len())) {
        return Err(unstable());
    }
    observe_private_record(profile, workspace_key, checkpoint_id, Shelf::Review, |file, size| {
        let mut bytes = Vec::with_capacity(size as usize);
        file.take(size + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != size {
            return Err(unstable());
        }
        Ok(project(&bytes))
    })
}

enum Shelf {
    Output,
    Review,
}

fn observe_private_record<T>(
    profile: &File,
    owner_hex: &str,
    reference: &str,
    store: Shelf,
    consume: impl FnOnce(&File, u64) -> io::Result<T>,
) -> io::Result<T> {
    let (directory, extension, limit) = match store {
        Shelf::Output => ("output-spills", "log", 32 * 1024 * 1024),
        Shelf::Review => ("review-checkpoints", "json", 64 * 1024 * 1024),
    };
    if owner_hex.len() != 32 || !owner_hex.bytes().all(|b| b.is_ascii_hexdigit())
        || !reference.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)) {
        return Err(unstable());
    }
    // SAFETY: geteuid has no arguments and obtains the local owner UID.
    let uid = unsafe { libc::geteuid() };
    let private = |m: &fs::Metadata| m.uid() == uid && m.mode() & 0o077 == 0;
    let state = profile.metadata()?;
    if !state.is_dir() || !private(&state) {
        return Err(unstable());
    }
    let shelf = open_directory(profile, directory)?;
    let owner = open_directory(&shelf, owner_hex)?;
    let shelf_before = shelf.metadata()?;
    let owner_before = owner.metadata()?;
    if !private(&shelf_before) || !private(&owner_before) { return Err(unstable()); }
    let leaf = format!("{reference}.{extension}");
    let pin = || open_at(owner.as_raw_fd(), leaf.as_bytes(), libc::O_PATH | libc::O_CLOEXEC,
        NO_XDEV | NO_SYMLINKS | BENEATH);
    let held = pin()?;
    let before = held.metadata()?;
    if !before.is_file() || before.nlink() != 1 || !private(&before) || before.len() > limit {
        return Err(unstable());
    }
    let file = File::open(format!("/proc/self/fd/{}", held.as_raw_fd()))?;
    if stable(&file.metadata()?) != stable(&before) { return Err(unstable()); }
    let result = consume(&file, before.len())?;
    let current_shelf = open_directory(profile, directory)?;
    let current_owner = open_directory(&current_shelf, owner_hex)?;
    let directory_identity = |m: &fs::Metadata| (m.dev(), m.ino(), m.uid(), m.gid(), m.mode());
    if directory_identity(&profile.metadata()?) != directory_identity(&state)
        || directory_identity(&current_shelf.metadata()?) != directory_identity(&shelf_before)
        || directory_identity(&current_owner.metadata()?) != directory_identity(&owner_before)
        || stable(&pin()?.metadata()?) != stable(&before) || stable(&file.metadata()?) != stable(&before) {
        return Err(unstable());
    }
    Ok(result)
}


#[cfg(test)]
mod alias_tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn private_checkpoint_requires_same_owner_only_shelf_and_regular_leaf_after_projection() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        let shelf = state.join("review-checkpoints");
        let key = "0123456789abcdef0123456789abcdef";
        let id = "review_0123456789abcdef0123456789abcdef";
        let bucket = shelf.join(key);
        fs::create_dir_all(&bucket).unwrap();
        for path in [&state, &shelf, &bucket] {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let profile = pin(&state).unwrap();
        let leaf = bucket.join(format!("{id}.json"));
        fs::write(&leaf, b"saved").unwrap();
        let mode = |bits| fs::set_permissions(&leaf, fs::Permissions::from_mode(bits)).unwrap();
        mode(0o600);
        assert_eq!(with_review_checkpoint(&profile, key, id, |v| v.to_vec()).unwrap(), b"saved");
        let read = || with_review_checkpoint(&profile, key, id, |_| ());
        mode(0o644);
        assert!(read().is_err());
        mode(0o600);
        let alternate = bucket.join("copy");
        fs::hard_link(&leaf, &alternate).unwrap();
        assert!(read().is_err());
        fs::remove_file(&alternate).unwrap();
        let changed = with_review_checkpoint(&profile, key, id, |_| {
            fs::rename(&leaf, &alternate).unwrap();
            symlink(&alternate, &leaf).unwrap();
        });
        assert!(changed.is_err() && read().is_err());
        fs::remove_file(&leaf).unwrap();
        fs::rename(&alternate, &leaf).unwrap();
        let outside = state.join("renamed");
        assert!(with_review_checkpoint(&profile, key, id, |_| {
            fs::rename(&bucket, &outside).unwrap();
            symlink(&outside, &bucket).unwrap();
        }).is_err());
        assert!(read().is_err());
    }

    #[test]
    fn configured_alias_does_not_disclose_if_any_link_changes_during_the_read() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let profile = temp.path().join("profile");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&profile).unwrap();
        fs::write(source.join("first.txt"), b"same allowed bytes").unwrap();
        fs::write(source.join("second.txt"), b"same allowed bytes").unwrap();
        let alias = source.join("alias.txt");
        let intermediate = source.join("intermediate.txt");
        symlink("intermediate.txt", &alias).unwrap();
        symlink("first.txt", &intermediate).unwrap();
        let root = pin(&source).unwrap();
        let private = [profile.join("config.json")];
        let access = EntryAccess::Workspace(Some(ConfiguredAliases {
            raw_source: &source,
            physical_source: &source,
            profile: &profile,
            private_paths: &private,
        }));
        let result = observe_configured_entry(&root, "alias.txt", access, |file, _, _| {
            let mut data = Vec::new();
            (&*file).read_to_end(&mut data).unwrap();
            assert_eq!(data, b"same allowed bytes");
            fs::remove_file(&intermediate).unwrap();
            symlink("second.txt", &intermediate).unwrap();
            Ok(data)
        });
        assert!(result.is_err());
        // A new, independently authorized read may observe the new target.
        let now = observe_configured_entry(&root, "alias.txt", access, |file, _, _| {
            let mut data = Vec::new();
            (&*file).read_to_end(&mut data).unwrap();
            Ok(data)
        });
        assert_eq!(now.unwrap(), b"same allowed bytes");
    }

    #[test]
    fn configured_directory_alias_revalidates_protected_paths_and_link_chain() {
        use crate::directory_walk::{Budget, list_configured};

        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let profile = temp.path().join("profile");
        fs::create_dir_all(source.join("first")).unwrap();
        fs::create_dir(source.join("second")).unwrap();
        fs::create_dir(&profile).unwrap();
        for leaf in ["old.txt", "next.txt"] {
            for directory in ["first", "second"] {
                fs::write(source.join(directory).join(leaf), "ordinary inert entry").unwrap();
            }
        }
        let alias = source.join("listing");
        let private = [profile.join("audit")];
        symlink("first", &alias).unwrap();
        symlink(source.join("first/old.txt"), &private[0]).unwrap();
        let root = pin(&source).unwrap();
        let access = EntryAccess::Workspace(Some(ConfiguredAliases {
            raw_source: &source,
            physical_source: &source,
            profile: &profile,
            private_paths: &private,
        }));
        let pending = observe_configured_entry(&root, "listing", access, |dir, info, policy| {
            assert!(info.is_dir());
            let listing = list_configured(dir, "listing", 20, &[], &mut Budget::default(), policy)?;
            assert_eq!(listing["files"], serde_json::json!(["listing/next.txt"]));
            // The listed entry becomes private without changing the held
            // listing directory. Its stale name must not be disclosed.
            fs::remove_file(&private[0]).unwrap();
            symlink(source.join("first/next.txt"), &private[0]).unwrap();
            Ok(listing)
        });
        assert!(pending.is_err());
        let changed = observe_configured_entry(&root, "listing", access, |dir, _, policy| {
            let listing = list_configured(dir, "listing", 20, &[], &mut Budget::default(), policy)?;
            assert_eq!(listing["files"], serde_json::json!(["listing/old.txt"]));
            // Matching leaf names/bytes at another directory do not preserve
            // the admitted link or held root identity for an in-flight call.
            fs::remove_file(&alias).unwrap();
            symlink("second", &alias).unwrap();
            Ok(listing)
        });
        assert!(changed.is_err());
    }
}
