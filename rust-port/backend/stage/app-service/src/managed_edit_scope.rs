//! Held directory and Git-index custody for the private managed edit lane.
//! Valid only for one cooperating, isolated standalone SHA-1 worktree.
//! Do not call from requests or a configured/read-only project root.
#![cfg(target_os = "linux")]

use crate::managed_tracked_index::{StableIndex, read_index_v2};
use rustix::fs::{Mode, OFlags, openat};
use std::fs::{File, Metadata};

use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;

const MAX_FILE: u64 = 96 * 1024;
const MAX_CONFIG: u64 = 16 * 1024;

#[derive(Clone, Copy)]
pub(crate) struct ScopeWithheld;
type Result<T> = std::result::Result<T, ScopeWithheld>;

fn yes(condition: bool) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(ScopeWithheld)
    }
}

fn owner() -> u32 {
    // SAFETY: only reads the existing process identity.
    unsafe { libc::geteuid() }
}

fn id(m: &Metadata) -> (u64, u64) {
    (m.dev(), m.ino())
}

fn directory(m: &Metadata) -> bool {
    m.is_dir() && m.uid() == owner() && m.mode() & 0o7777 == 0o700
}

fn file(m: &Metadata, max: u64) -> bool {
    m.is_file() && m.nlink() == 1 && m.uid() == owner() && m.mode() & 0o7133 == 0 && m.len() <= max
}

fn entry(base: &File, literal: &str, dir: bool) -> Result<File> {
    let mut flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    if dir {
        flags |= OFlags::DIRECTORY;
    }
    openat(base, literal, flags, Mode::empty())
        .map(File::from)
        .map_err(|_| ScopeWithheld)
}

fn md(f: &File) -> Result<Metadata> {
    f.metadata().map_err(|_| ScopeWithheld)
}

fn file_bytes(f: &File, cap: u64) -> Result<Vec<u8>> {
    use std::os::unix::fs::FileExt;
    let a = md(f)?;
    yes(file(&a, cap))?;
    let mut b = vec![0; a.len() as usize];
    f.read_exact_at(&mut b, 0).map_err(|_| ScopeWithheld)?;
    let mut end = [0];
    yes(f.read_at(&mut end, a.len()).map_err(|_| ScopeWithheld)? == 0)?;
    let z = md(f)?;
    yes(id(&a) == id(&z)
        && a.len() == z.len()
        && a.mode() == z.mode()
        && a.uid() == z.uid()
        && a.gid() == z.gid()
        && a.nlink() == z.nlink()
        && a.ctime() == z.ctime()
        && a.ctime_nsec() == z.ctime_nsec()
        && a.mtime() == z.mtime()
        && a.mtime_nsec() == z.mtime_nsec())?;
    Ok(b)
}

/// Accept the conventional empty SHA-1 repo configuration only. No includes,
/// alternates, external index/config, separate Git dir or config-driven IO.
/// This deliberately withholds unrelated regular repos in the first proof.
fn supported_config(bytes: &[u8]) -> Result<()> {
    let s = std::str::from_utf8(bytes).map_err(|_| ScopeWithheld)?;
    let mut section = 0_u8;
    let mut version = false;
    let mut not_bare = false;
    let mut file_mode = false;
    let mut log_refs = false;
    let mut no_crlf_conversion = false;
    let mut index_v2 = false;
    for row in s.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if row == "[core]" && section == 0 {
            section = 1;
            continue;
        }
        if row == "[index]" && section == 1 {
            section = 2;
            continue;
        }
        let (k, v) = row.split_once('=').ok_or(ScopeWithheld)?;
        match (section, k.trim(), v.trim()) {
            (1, "repositoryformatversion", "0") if !version => version = true,
            (1, "bare", "false") if !not_bare => not_bare = true,
            (1, "filemode", "true" | "false") if !file_mode => file_mode = true,
            (1, "logallrefupdates", "true" | "false") if !log_refs => log_refs = true,
            (1, "autocrlf", "false") if !no_crlf_conversion => no_crlf_conversion = true,
            (2, "version", "2") if !index_v2 => index_v2 = true,
            _ => return Err(ScopeWithheld),
        }
    }
    yes(section != 0 && version && not_bare && (section != 2 || index_v2))
}

fn absent(base: &File, name: &str) -> bool {
    match rustix::fs::statat(base, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW) {
        Err(rustix::io::Errno::NOENT) => true,
        _ => false,
    }
}

/// Owns a lock on the exact preadmitted root directory handle, honourable
/// only by this lane's cooperating owners. Never represents a same-UID
/// sandbox or proof that unrelated programs cannot mutate the repo.
pub(crate) struct ManagedScope {
    root: File,
    git_id: (u64, u64),
    config_file: File,
    config_bytes: Vec<u8>,
    objects_id: (u64, u64),
    stable_index: StableIndex,
    pinned_leaf: File,
    label: String,
}

impl ManagedScope {
    /// Must receive its root as a local owner-admitted inherited directory
    /// descriptor, not a string opened by this function. At startup verify
    /// the approved tracked SHA and index bytes; the lane never stages them.
    pub(crate) fn hold(root: File, label: &str, index: [u8; 32], blob: [u8; 20]) -> Result<Self> {
        yes(crate::released_read::ordinary(label)
            && !label.starts_with('.')
            && !label.contains('/'))?;
        let parent = md(&root)?;
        yes(directory(&parent))?;
        // SAFETY: advisory flock on the fd held for the lifetime of this object.
        yes(unsafe { libc::flock(root.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0)?;
        let git = entry(&root, ".git", true)?;
        let gm = md(&git)?;
        yes(directory(&gm) && gm.dev() == parent.dev())?;
        yes(absent(&git, "commondir")
            && absent(&git, "index.lock")
            && absent(&git, "config.worktree"))?;
        let cfg = entry(&git, "config", false)?;
        let data = file_bytes(&cfg, MAX_CONFIG)?;
        supported_config(&data)?;
        let objects = entry(&git, "objects", true)?;
        let om = md(&objects)?;
        yes(directory(&om) && om.dev() == parent.dev())?;
        let info = entry(&objects, "info", true)?;
        yes(directory(&md(&info)?)
            && absent(&info, "alternates")
            && absent(&info, "http-alternates"))?;
        let slot = entry(&git, "index", false)?;
        let im = md(&slot)?;
        yes(file(&im, 128 * 1024) && im.dev() == parent.dev())?;
        let stable = read_index_v2(&slot, label).map_err(|_| ScopeWithheld)?;
        yes(stable.binding().full_index_sha256() == index && stable.binding().blob_sha1() == blob)?;
        let leaf = entry(&root, label, false)?;
        let lm = md(&leaf)?;
        yes(file(&lm, MAX_FILE) && lm.dev() == parent.dev())?;
        let v = Self {
            root,
            git_id: id(&gm),
            config_file: cfg,
            config_bytes: data,
            objects_id: id(&om),
            stable_index: stable,
            pinned_leaf: leaf,
            label: label.into(),
        };
        yes(v.current_scope())?;
        Ok(v)
    }

    /// Check still-named metadata/index against held originals. Do not use
    /// old file identity here: after a publish only the writer can verify the
    /// new inode current slot. No root discovery or authority refresh.
    pub(crate) fn current_scope(&self) -> bool {
        self.check_scope().is_ok()
    }

    fn check_scope(&self) -> Result<()> {
        yes(directory(&md(&self.root)?))?;
        let git = entry(&self.root, ".git", true)?;
        let gm = md(&git)?;
        yes(directory(&gm) && id(&gm) == self.git_id)?;
        yes(absent(&git, "commondir")
            && absent(&git, "index.lock")
            && absent(&git, "config.worktree"))?;
        let cfg = entry(&git, "config", false)?;
        yes(id(&md(&cfg)?) == id(&md(&self.config_file)?)
            && file_bytes(&cfg, MAX_CONFIG)? == self.config_bytes)?;
        let objects = entry(&git, "objects", true)?;
        let om = md(&objects)?;
        yes(directory(&om) && id(&om) == self.objects_id)?;
        let info = entry(&objects, "info", true)?;
        yes(directory(&md(&info)?)
            && absent(&info, "alternates")
            && absent(&info, "http-alternates"))?;
        let index = entry(&git, "index", false)?;
        yes(file(&md(&index)?, 128 * 1024))?;
        let reread = read_index_v2(&index, &self.label).map_err(|_| ScopeWithheld)?;
        yes(reread.binding().label() == self.label
            && reread.binding().exact_entry_sha256()
                == self.stable_index.binding().exact_entry_sha256()
            && reread == self.stable_index)
    }

    /// A separate read-only review session still has to present its own
    /// approved scope. These exact handles do not read the current leaf or
    /// grant permission to review arbitrary files.
    pub(crate) fn held_review_mount(&self) -> Result<(File, File, &StableIndex)> {
        self.check_scope()?;
        let git = entry(&self.root, ".git", true)?;
        let objects = entry(&git, "objects", true)?;
        let gm = md(&git)?;
        let om = md(&objects)?;
        yes(directory(&gm) && id(&gm)==self.git_id && directory(&om) &&
            id(&om)==self.objects_id)?;
        Ok((git, objects, &self.stable_index))
    }

    pub(crate) fn root(&self) -> &File {
        &self.root
    }
    pub(crate) fn approved_leaf(&self) -> &File {
        &self.pinned_leaf
    }
    pub(crate) fn approved_label(&self) -> &str {
        &self.label
    }
    pub(crate) fn held_bytes(&self) -> Result<Vec<u8>> {
        file_bytes(&self.pinned_leaf, MAX_FILE)
    }
    pub(crate) fn verify_tracked_base(&self, bytes: &[u8]) -> Result<[u8; 32]> {
        self.stable_index
            .binding()
            .verify_worktree_before(bytes)
            .map_err(|_| ScopeWithheld)
    }
}
