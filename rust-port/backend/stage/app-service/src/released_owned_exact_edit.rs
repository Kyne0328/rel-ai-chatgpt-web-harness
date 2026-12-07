//! Linux file transaction for an independently approved, single tracked leaf.
//! Both exact editing and index restore use the same private publication engine.
//! This is not a grant, request parser, launcher, routing hook, or Git client.
//! Only use in an exclusive managed worktree held by the trusted caller.
#![cfg(target_os = "linux")]

use relai_exact_replace::find_exact;
use sha2::{Digest, Sha256};
use std::{
    ffi::{CStr, CString},
    fs::{File, Metadata},
    io::{self, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{FileExt, MetadataExt},
    },
};

pub(crate) type EditDigest = [u8; 32];
const MAX_FILE: usize = 96 * 1024;
const MAX_REPLACEMENT: usize = 24 * 1024;

/// The caller, not this module, must hold the one-use managed-writer lease
/// and the exact owner/leaf/index approval. Never deserialize this type:
/// both handles and the recheck are separately admitted process resources.
pub(crate) struct PinnedExactTarget<'a> {
    /// Already-open, sync-capable ordinary private directory (not O_PATH).
    pub(crate) parent: &'a File,
    /// Already-open *readable* exact approved regular file, never an index fd.
    pub(crate) approved_file: &'a File,
    /// Independently approved literal single leaf; not a request path.
    pub(crate) approved_leaf: &'a str,
    pub(crate) approved_before: EditDigest,
    pub(crate) approved_needle: EditDigest,
    pub(crate) approved_replacement: EditDigest,
    pub(crate) approved_after: EditDigest,
    /// Reprove live managed custody, root/parent binding, exact tracked slot
    /// and unchanged independently held index. This hook must be read-only,
    /// not try to verify the *old* leaf after rename (engine owns leaf checks),
    /// and never refresh or issue authority upon mismatch.
    pub(crate) recheck_scope: &'a dyn Fn() -> bool,
}

// The shared engine only knows the already-admitted handles and recheck.
// It cannot be called by the public dispatcher or authorize a new operation.
struct AtomicLeaf<'a> {
    parent: &'a File,
    approved_file: &'a File,
    recheck_scope: &'a dyn Fn() -> bool,
}

#[path = "released_owned_index_restore.rs"]
mod index_restore;
pub(crate) use index_restore::{PinnedIndexRestore, RestoreOutcome, RestorePhase, restore_indexed};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EditPhase {
    Preview,
    Apply,
}

pub(crate) struct ExactReplacement<'a> {
    pub(crate) phase: EditPhase,
    pub(crate) expected_sha256: EditDigest,
    pub(crate) old_text: &'a str,
    pub(crate) new_text: &'a str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MutationEffect {
    None,
    Applied,
    Unknown,
}

/// No arguments, paths, raw bytes, authority identifiers, or OS errors.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EditOutcome {
    pub(crate) dry_run: bool,
    pub(crate) changed: bool,
    pub(crate) effect: MutationEffect,
    pub(crate) old_sha256: EditDigest,
    pub(crate) new_sha256: EditDigest,
    pub(crate) bytes: usize,
    /// True only after an actual mutation, sync, and exact fresh verification.
    pub(crate) verified: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EditFaultKind {
    InvalidInput,
    ScopeChanged,
    UnsupportedFile,
    FileUnavailable,
    StaleSource,
    NoExactMatch,
    AmbiguousMatch,
    OutputTooLarge,
    StagingFailed,
    PublicationUnverified,
    VerificationFailed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EditFault {
    pub(crate) kind: EditFaultKind,
    pub(crate) effect: MutationEffect,
    /// Diagnostic only. Never automatically look for/remove other files.
    pub(crate) staging_cleanup_unverified: bool,
}

type Checked<T> = Result<T, EditFaultKind>;

fn digest(bytes: &[u8]) -> EditDigest {
    Sha256::digest(bytes).into()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Identity(u64, u64);

impl Identity {
    fn of(m: &Metadata) -> Self {
        Self(m.dev(), m.ino())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct LeafStamp {
    identity: Identity,
    owner: u32,
    group: u32,
    mode: u32,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl LeafStamp {
    /// A single-link, nonexecuting, owner-readable/writable ordinary text
    /// leaf only. Refuse group/other writes and all privileged mode bits.
    fn of(m: &Metadata, owner: u32) -> Checked<Self> {
        let mode = m.mode() & 0o7777;
        if !m.is_file()
            || m.nlink() != 1
            || m.uid() != owner
            || mode & 0o600 != 0o600
            || mode & 0o7133 != 0
            || m.len() > MAX_FILE as u64
        {
            return Err(EditFaultKind::UnsupportedFile);
        }
        Ok(Self {
            identity: Identity::of(m),
            owner: m.uid(),
            group: m.gid(),
            mode,
            size: m.len(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        })
    }
}

fn name_of(raw: &str) -> Checked<CString> {
    // First vertical slice: one ordinary .md/.txt leaf, including README.
    // Beyond this mechanical guard, the upstream grant must apply the owner
    // policy and content/secret admission before passing the capability.
    let lower = raw.to_ascii_lowercase();
    let (stem, suffix) = lower.rsplit_once('.').ok_or(EditFaultKind::InvalidInput)?;
    if !(1..=62).contains(&stem.len())
        || !matches!(suffix, "md" | "txt")
        || !stem.as_bytes()[0].is_ascii_alphanumeric()
        || !stem
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        || matches!(
            stem,
            "secret"
                | "secrets"
                | "credential"
                | "credentials"
                | "password"
                | "passwords"
                | "tokens"
        )
    {
        return Err(EditFaultKind::InvalidInput);
    }
    CString::new(raw).map_err(|_| EditFaultKind::InvalidInput)
}

/// Opens relative to an already-pinned private parent, never a request path.
fn at(parent: &File, name: &CStr, flags: libc::c_int, mode: libc::mode_t) -> io::Result<File> {
    // SAFETY: name is NUL-terminated, parent is a live fd; result > -1 is owned.
    let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags, mode) };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        // SAFETY: successful openat returns a new owned fd.
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

fn metadata(file: &File) -> Checked<Metadata> {
    file.metadata().map_err(|_| EditFaultKind::FileUnavailable)
}

/// O_PATH checks the directory entry without reading a substituted file or
/// following a symlink. It is used for both target and temporary name checks.
fn name_handle(parent: &File, name: &CStr) -> io::Result<File> {
    at(
        parent,
        name,
        libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        0,
    )
}

fn named_stamp(parent: &File, name: &CStr, uid: u32) -> Checked<LeafStamp> {
    let file = name_handle(parent, name).map_err(|_| EditFaultKind::FileUnavailable)?;
    LeafStamp::of(&metadata(&file)?, uid)
}

fn parent_identity(parent: &File, uid: u32) -> Checked<Identity> {
    let m = metadata(parent)?;
    // SAFETY: fcntl F_GETFL reads flags on the given live fd, no vararg.
    let flags = unsafe { libc::fcntl(parent.as_raw_fd(), libc::F_GETFL) };
    if flags < 0
        || flags & libc::O_PATH != 0
        || !m.is_dir()
        || m.uid() != uid
        || m.mode() & 0o7777 != 0o700
    {
        return Err(EditFaultKind::UnsupportedFile);
    }
    Ok(Identity::of(&m))
}

fn xattr_free(file: &File) -> Checked<()> {
    // Read only the size of the attribute name list. Refuse files with ACLs
    // or xattrs (or unknown metadata) rather than silently discard any.
    // SAFETY: null buffer + size 0 is the documented length-only operation.
    let size = unsafe { libc::flistxattr(file.as_raw_fd(), std::ptr::null_mut(), 0) };
    if size == 0 {
        Ok(())
    } else {
        Err(EditFaultKind::UnsupportedFile)
    }
}

fn read_stable(file: &File, uid: u32) -> Checked<(LeafStamp, Vec<u8>)> {
    let before = LeafStamp::of(&metadata(file)?, uid)?;
    xattr_free(file)?;
    let size = usize::try_from(before.size).map_err(|_| EditFaultKind::UnsupportedFile)?;
    let mut bytes = vec![0_u8; size];
    file.read_exact_at(&mut bytes, 0)
        .map_err(|_| EditFaultKind::StaleSource)?;
    let excess = file
        .read_at(&mut [0_u8; 1], before.size)
        .map_err(|_| EditFaultKind::FileUnavailable)?;
    if excess != 0 || LeafStamp::of(&metadata(file)?, uid)? != before {
        return Err(EditFaultKind::StaleSource);
    }
    Ok((before, bytes))
}

fn text(bytes: &[u8]) -> Checked<&str> {
    let text = std::str::from_utf8(bytes).map_err(|_| EditFaultKind::UnsupportedFile)?;
    if bytes
        .iter()
        .any(|b| b.is_ascii_control() && !matches!(b, b'\t' | b'\n' | b'\r'))
    {
        return Err(EditFaultKind::UnsupportedFile);
    }
    Ok(text)
}

fn plan(before: &[u8], old: &str, new: &str) -> Checked<Vec<u8>> {
    if old.is_empty() || old.len() > MAX_REPLACEMENT || new.len() > MAX_REPLACEMENT {
        return Err(EditFaultKind::InvalidInput);
    }
    text(old.as_bytes()).map_err(|_| EditFaultKind::InvalidInput)?;
    text(new.as_bytes()).map_err(|_| EditFaultKind::InvalidInput)?;
    text(before)?;
    let found = find_exact(old.as_bytes(), before, 1).map_err(|_| EditFaultKind::InvalidInput)?;
    let span = found.selected.ok_or(EditFaultKind::NoExactMatch)?;
    if found.count != 1 {
        return Err(EditFaultKind::AmbiguousMatch);
    }
    let first = usize::try_from(span.start).map_err(|_| EditFaultKind::InvalidInput)?;
    let end = usize::try_from(span.end).map_err(|_| EditFaultKind::InvalidInput)?;
    if before.get(first..end) != Some(old.as_bytes()) {
        return Err(EditFaultKind::InvalidInput);
    }
    let len = before.len() - old.len() + new.len();
    if len > MAX_FILE {
        return Err(EditFaultKind::OutputTooLarge);
    }
    let mut result = Vec::with_capacity(len);
    result.extend_from_slice(&before[..first]);
    result.extend_from_slice(new.as_bytes());
    result.extend_from_slice(&before[end..]);
    Ok(result)
}

fn check_parent_and_scope(target: &AtomicLeaf<'_>, parent: Identity, owner: u32) -> Checked<()> {
    if !(target.recheck_scope)() || parent_identity(target.parent, owner).ok() != Some(parent) {
        return Err(EditFaultKind::ScopeChanged);
    }
    Ok(())
}

struct Staged {
    name: CString,
    fd: File,
}

impl Staged {
    fn create(parent: &File) -> Checked<Self> {
        let mut nonce = [0_u8; 16];
        // SAFETY: pointer is writable for nonce.len() bytes.
        let bytes = unsafe { libc::getrandom(nonce.as_mut_ptr().cast(), nonce.len(), 0) };
        if bytes != nonce.len() as isize {
            return Err(EditFaultKind::StagingFailed);
        }
        let mut name = String::from(".relai-owned-edit-");
        for v in nonce {
            use std::fmt::Write as _;
            write!(&mut name, "{v:02x}").map_err(|_| EditFaultKind::StagingFailed)?;
        }
        let name = CString::new(name).map_err(|_| EditFaultKind::StagingFailed)?;
        let fd = at(
            parent,
            &name,
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )
        .map_err(|_| EditFaultKind::StagingFailed)?;
        Ok(Self { name, fd })
    }

    /// Unlink only the generator-created staging name while it still points
    /// to this exact owned inode. Never touch the target name on error.
    fn cleanup(&self, parent: &File) -> bool {
        let named = match name_handle(parent, &self.name) {
            Ok(named) => named,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return true,
            Err(_) => return false,
        };
        let mapped = match (named.metadata(), self.fd.metadata()) {
            (Ok(named), Ok(staged)) => {
                named.is_file()
                    && named.nlink() == 1
                    && Identity::of(&named) == Identity::of(&staged)
            }
            _ => false,
        };
        if !mapped {
            return false;
        }
        // SAFETY: private managed parent is still held; only the exact
        // creation name above and no recursive/other unlink is used.
        unsafe { libc::unlinkat(parent.as_raw_fd(), self.name.as_ptr(), 0) == 0 }
    }
}

fn publication(
    target: &AtomicLeaf<'_>,
    name: &CStr,
    owner: u32,
    parent: Identity,
    original: LeafStamp,
    before: &[u8],
    next: &[u8],
    staged: &mut Staged,
    attempted: &mut bool,
) -> Checked<()> {
    staged
        .fd
        .write_all(next)
        .map_err(|_| EditFaultKind::StagingFailed)?;
    // SAFETY: fchmod only affects the exclusive staging fd. Preserve
    // ordinary permission bits already checked on the original file.
    if unsafe { libc::fchmod(staged.fd.as_raw_fd(), original.mode as libc::mode_t) } != 0 {
        return Err(EditFaultKind::StagingFailed);
    }
    staged
        .fd
        .sync_all()
        .map_err(|_| EditFaultKind::StagingFailed)?;
    let (staged_stamp, staged_bytes) =
        read_stable(&staged.fd, owner).map_err(|_| EditFaultKind::StagingFailed)?;
    if staged_bytes != next
        || staged_stamp.mode != original.mode
        || staged_stamp.group != original.group
        || staged_stamp.identity.0 != parent.0
    {
        return Err(EditFaultKind::StagingFailed);
    }

    check_parent_and_scope(target, parent, owner)?;
    let (fresh, prior_bytes) = read_stable(target.approved_file, owner)?;
    if fresh != original
        || prior_bytes != before
        || named_stamp(target.parent, name, owner)? != original
    {
        return Err(EditFaultKind::StaleSource);
    }
    if named_stamp(target.parent, &staged.name, owner)? != staged_stamp {
        return Err(EditFaultKind::StagingFailed);
    }

    // Atomic publication of the single name in this directory, not a POSIX
    // compare-and-swap against an uncooperative external writer. The caller's
    // isolated managed worktree remains an essential authority prerequisite.
    *attempted = true;
    // SAFETY: both names are stable NUL strings in the same pinned parent.
    if unsafe {
        libc::renameat(
            target.parent.as_raw_fd(),
            staged.name.as_ptr(),
            target.parent.as_raw_fd(),
            name.as_ptr(),
        )
    } != 0
    {
        return Err(EditFaultKind::PublicationUnverified);
    }

    target
        .parent
        .sync_all()
        .map_err(|_| EditFaultKind::VerificationFailed)?;
    check_parent_and_scope(target, parent, owner)?;
    // Check inode/type first, then freshly reopen the exact published name.
    // Mode and new bytes are independently re-read from that fresh fd.
    let named = named_stamp(target.parent, name, owner)?;
    if named.identity != staged_stamp.identity
        || named.group != original.group
        || named.mode != original.mode
    {
        return Err(EditFaultKind::VerificationFailed);
    }
    let observed = at(
        target.parent,
        name,
        libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        0,
    )
    .map_err(|_| EditFaultKind::VerificationFailed)?;
    if LeafStamp::of(&metadata(&observed)?, owner)? != named {
        return Err(EditFaultKind::VerificationFailed);
    }
    let (observed_stamp, readback) = read_stable(&observed, owner)?;
    if observed_stamp != named || readback != next || digest(&readback) != digest(next) {
        return Err(EditFaultKind::VerificationFailed);
    }
    // Observe index and the published leaf once more immediately before the
    // receipt. Any post-publication disagreement remains unknown.
    check_parent_and_scope(target, parent, owner)?;
    if named_stamp(target.parent, name, owner)? != observed_stamp {
        return Err(EditFaultKind::VerificationFailed);
    }
    Ok(())
}

fn untouched(kind: EditFaultKind) -> EditFault {
    EditFault {
        kind,
        effect: MutationEffect::None,
        staging_cleanup_unverified: false,
    }
}

fn publish_changed(
    target: &AtomicLeaf<'_>,
    name: &CStr,
    owner: u32,
    parent: Identity,
    original: LeafStamp,
    before: &[u8],
    next: &[u8],
) -> Result<(), EditFault> {
    let mut staged = Staged::create(target.parent).map_err(untouched)?;
    let mut attempted = false;
    if let Err(kind) = publication(
        target,
        name,
        owner,
        parent,
        original,
        before,
        next,
        &mut staged,
        &mut attempted,
    ) {
        // Cleanup removes only the exact temporary inode, if still safely
        // attributable. Do not restore the target, retry, or assert no effect
        // after attempting publication even if a later call returns an error.
        let clean = staged.cleanup(target.parent);
        return Err(EditFault {
            kind,
            effect: if attempted {
                MutationEffect::Unknown
            } else {
                MutationEffect::None
            },
            staging_cleanup_unverified: !clean,
        });
    }
    Ok(())
}

pub(crate) fn exact_edit(
    target: &PinnedExactTarget<'_>,
    request: ExactReplacement<'_>,
) -> Result<EditOutcome, EditFault> {
    let name = name_of(target.approved_leaf).map_err(untouched)?;
    let atomic = AtomicLeaf {
        parent: target.parent,
        approved_file: target.approved_file,
        recheck_scope: target.recheck_scope,
    };
    if request.expected_sha256 != target.approved_before
        || request.old_text.len() > MAX_REPLACEMENT
        || request.new_text.len() > MAX_REPLACEMENT
        || digest(request.old_text.as_bytes()) != target.approved_needle
        || digest(request.new_text.as_bytes()) != target.approved_replacement
    {
        return Err(untouched(EditFaultKind::InvalidInput));
    }
    // SAFETY: geteuid reads this process's effective local owner.
    let owner = unsafe { libc::geteuid() };
    let parent = parent_identity(target.parent, owner).map_err(untouched)?;
    check_parent_and_scope(&atomic, parent, owner).map_err(untouched)?;
    let (original, before) = read_stable(target.approved_file, owner).map_err(untouched)?;
    if original.identity.0 != parent.0
        || named_stamp(target.parent, &name, owner).map_err(untouched)? != original
        || digest(&before) != target.approved_before
    {
        return Err(untouched(EditFaultKind::StaleSource));
    }
    let next = plan(&before, request.old_text, request.new_text).map_err(untouched)?;
    let after = digest(&next);
    if after != target.approved_after {
        return Err(untouched(EditFaultKind::ScopeChanged));
    }
    let changed = before != next;
    let dry_run = request.phase == EditPhase::Preview;
    if dry_run || !changed {
        // An explicit preview never creates staging, touches modes, syncs, or
        // opens the target writable. No-match and ambiguity already refused.
        check_parent_and_scope(&atomic, parent, owner).map_err(untouched)?;
        if named_stamp(target.parent, &name, owner).map_err(untouched)? != original {
            return Err(untouched(EditFaultKind::StaleSource));
        }
        return Ok(EditOutcome {
            dry_run,
            changed,
            effect: MutationEffect::None,
            old_sha256: target.approved_before,
            new_sha256: after,
            bytes: next.len(),
            verified: false,
        });
    }

    publish_changed(&atomic, &name, owner, parent, original, &before, &next)?;
    Ok(EditOutcome {
        dry_run: false,
        changed: true,
        effect: MutationEffect::Applied,
        old_sha256: target.approved_before,
        new_sha256: after,
        bytes: next.len(),
        verified: true,
    })
}

#[cfg(test)]
mod source_only {
    use super::*;

    #[test]
    fn exact_literal_comparison_and_no_change_are_distinct_from_refusal() {
        assert_eq!(
            plan(b"prefix\r\nalpha\r\nend\r\n", "alpha", "beta").unwrap(),
            b"prefix\r\nbeta\r\nend\r\n"
        );
        assert_eq!(plan(b"alpha", "alpha", "alpha").unwrap(), b"alpha");
        assert_eq!(
            plan(b"other", "alpha", "alpha"),
            Err(EditFaultKind::NoExactMatch)
        );
        assert_eq!(
            plan(b"alpha alpha", "alpha", "alpha"),
            Err(EditFaultKind::AmbiguousMatch)
        );
        assert_eq!(plan(b"edit just X", "X", "").unwrap(), b"edit just ");
        assert_eq!(
            plan(b"alpha\0", "alpha", "beta"),
            Err(EditFaultKind::UnsupportedFile)
        );
    }

    #[test]
    fn missing_private_or_nonordinary_leaf_names_never_gain_capability() {
        for s in [
            "",
            ".",
            "..",
            ".git",
            ".env",
            "secrets.txt",
            "a/b.txt",
            "a\\b.txt",
            "path:leaf.md",
            "a*reads.md",
            "fixture.exe",
        ] {
            assert!(name_of(s).is_err(), "{s}");
        }
        assert!(name_of("README.md").is_ok());
    }
}
