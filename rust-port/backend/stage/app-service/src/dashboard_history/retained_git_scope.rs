//! A Linux-only reader for a selected, independently authorized two-revision repository.
//! Caller must first seal the effective selection, History, principal and policy; this
//! module cannot issue grants. A path or inode pair from an HTTP request is NOT a grant.
//! No Git commands, global attributes/config, worktree data, path-based fallback or writes.
#![cfg(target_os = "linux")]

use rustix::{
    fs::{self, Dir, Mode, OFlags as O, ResolveFlags as R},
    process,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fs::File,
    io::Read,
    os::{
        fd::AsRawFd,
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::Path,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Withheld;
type W<T> = Result<T, Withheld>;
fn ok(b: bool) -> W<()> {
    if b { Ok(()) } else { Err(Withheld) }
}
fn io<T, E>(v: Result<T, E>) -> W<T> {
    v.map_err(|_| Withheld)
}
const MAX_COMPRESSED: usize = 2 * 1024 * 1024 + 4096;
const OBJECT_OVERHEAD: usize = 2 * 4096 + 2 * 256;
const MAX_NODES: usize = 128;
const MAX_ANCESTORS: usize = 32;
const BASE_CONFIG: &[u8] =
    b"[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n\tbare = false\n";
const STOCK_CONFIG:&[u8]=b"[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n\tbare = false\n\tlogallrefupdates = true\n\tautocrlf = false\n";
const MINIMAL: &[&str] = &[
    "HEAD",
    "config",
    "objects",
    "refs",
    "index",
    "COMMIT_EDITMSG",
];
const STOCK: &[&str] = &[
    "HEAD",
    "config",
    "objects",
    "refs",
    "index",
    "COMMIT_EDITMSG",
    "branches",
    "description",
    "hooks",
    "info",
    "logs",
];
const HOOKS: &[&str] = &[
    "applypatch-msg.sample",
    "commit-msg.sample",
    "fsmonitor-watchman.sample",
    "post-update.sample",
    "pre-applypatch.sample",
    "pre-commit.sample",
    "pre-merge-commit.sample",
    "pre-push.sample",
    "pre-rebase.sample",
    "pre-receive.sample",
    "prepare-commit-msg.sample",
    "push-to-checkout.sample",
    "sendemail-validate.sample",
    "update.sample",
];

/// Only accept configured overrides to stock built-in rules from the owner's sealed policy.
/// All nonempty path/name filters currently withhold rather than approximate Git or Rel.AI.
/// Do not drop unknown fields or default a failed policy parse to an empty list.
pub struct Policy<'a> {
    pub include_roots: &'a [String],
    pub exclude_paths: &'a [String],
    pub exclude_names: &'a [String],
}
impl Policy<'_> {
    fn admit(&self, leaf: &str) -> W<()> {
        ok(self.include_roots.is_empty()
            && self.exclude_paths.is_empty()
            && self.exclude_names.is_empty())?;
        if crate::normal_config::retained_scope::retained_markdown_leaf(leaf) {
            return Ok(());
        }
        let base = leaf.strip_suffix(".txt").ok_or(Withheld)?;
        ok((1..=61).contains(&base.len())
            && base.as_bytes()[0].is_ascii_alphanumeric()
            && base
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            && !matches!(
                base.to_ascii_lowercase().as_str(),
                "secret" | "secrets" | "credential" | "credentials" | "con" | "prn" | "aux" | "nul"
            ))
    }
}
fn hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
}
fn component(s: &OsStr) -> W<()> {
    let b = s.as_bytes();
    ok(!b.is_empty()
        && b.len() <= 255
        && b != b"."
        && b != b".."
        && !b.contains(&0)
        && !b.contains(&b'/'))
}
fn flags() -> R {
    R::BENEATH | R::NO_MAGICLINKS | R::NO_SYMLINKS
}
fn open_node(at: &File, name: &OsStr, dir: bool, within: bool) -> W<File> {
    component(name)?;
    io(fs::openat2(
        at,
        name,
        O::PATH | O::CLOEXEC | O::NOFOLLOW | if dir { O::DIRECTORY } else { O::empty() },
        Mode::empty(),
        flags() | if within { R::NO_XDEV } else { R::empty() },
    ))
    .map(Into::into)
}
#[derive(Clone, Eq, PartialEq)]
struct Stamp {
    dev: u64,
    ino: u64,
    mode: u32,
    uid: u32,
    gid: u32,
    links: u64,
    len: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
}
impl Stamp {
    fn read(f: &File) -> W<Self> {
        let m = io(f.metadata())?;
        Ok(Self {
            dev: m.dev(),
            ino: m.ino(),
            mode: m.mode(),
            uid: m.uid(),
            gid: m.gid(),
            links: m.nlink(),
            len: m.size(),
            mtime: (m.mtime(), m.mtime_nsec()),
            ctime: (m.ctime(), m.ctime_nsec()),
        })
    }
    fn id(&self) -> (u64, u64) {
        (self.dev, self.ino)
    }
    fn trusted(&self, dir: bool, ancestor: bool) -> W<()> {
        ok(
            (self.uid == process::geteuid().as_raw() || ancestor && self.uid == 0)
                && self.mode & 0o022 == 0
                && if dir {
                    self.mode & 0o170000 == 0o040000
                } else {
                    self.mode & 0o170000 == 0o100000 && self.links == 1
                },
        )
    }
    fn same(&self, s: &Self, ancestor: bool) -> bool {
        if ancestor {
            self.id() == s.id() && (self.mode, self.uid, self.gid) == (s.mode, s.uid, s.gid)
        } else {
            self == s
        }
    }
}
fn local_fs(f: &File) -> W<()> {
    // Unrecognized, network, FUSE and stacked FS types withhold; no remote object source.
    ok(matches!(
        io(fs::fstatfs(f))?.f_type as u64,
        0xef53 | 0x58465342 | 0x9123683e | 0x01021994
    ))
}
struct Node {
    f: File,
    stamp: Stamp,
    parent: Option<(usize, std::ffi::OsString)>,
    dir: bool,
    ancestor: bool,
    within: bool,
}
struct Chain {
    nodes: Vec<Node>,
}
impl Chain {
    fn new(f: File) -> W<Self> {
        local_fs(&f)?;
        let stamp = Stamp::read(&f)?;
        stamp.trusted(true, true)?;
        Ok(Self {
            nodes: vec![Node {
                f,
                stamp,
                parent: None,
                dir: true,
                ancestor: true,
                within: false,
            }],
        })
    }
    fn node(
        &mut self,
        p: usize,
        name: &OsStr,
        dir: bool,
        ancestor: bool,
        within: bool,
    ) -> W<usize> {
        ok(self.nodes.len() < MAX_NODES)?;
        let f = open_node(&self.nodes[p].f, name, dir, within)?;
        if !within {
            local_fs(&f)?;
        }
        let stamp = Stamp::read(&f)?;
        stamp.trusted(dir, ancestor)?;
        let i = self.nodes.len();
        self.nodes.push(Node {
            f,
            stamp,
            parent: Some((p, name.to_os_string())),
            dir,
            ancestor,
            within,
        });
        Ok(i)
    }
    fn add(&mut self, p: usize, n: &str, dir: bool) -> W<usize> {
        self.node(p, OsStr::new(n), dir, false, true)
    }
    fn validate(&self) -> W<()> {
        for n in &self.nodes {
            ok(n.stamp.same(&Stamp::read(&n.f)?, n.ancestor))?;
            if let Some((p, name)) = &n.parent {
                let f = open_node(&self.nodes[*p].f, name, n.dir, n.within)?;
                ok(n.stamp.same(&Stamp::read(&f)?, n.ancestor))?;
            }
        }
        Ok(())
    }
    fn absent(&self, p: usize, n: &str) -> W<()> {
        match fs::statat(&self.nodes[p].f, n, fs::AtFlags::SYMLINK_NOFOLLOW) {
            Err(rustix::io::Errno::NOENT) => Ok(()),
            _ => Err(Withheld),
        }
    }
    fn names(&self, p: usize, cap: usize) -> W<BTreeSet<String>> {
        // Reopen this directory itself, not the path that originally resolved to it.
        let f = io(fs::openat2(
            &self.nodes[p].f,
            ".",
            O::RDONLY | O::DIRECTORY | O::CLOEXEC | O::NOATIME,
            Mode::empty(),
            flags() | R::NO_XDEV,
        ))?;
        let mut names = BTreeSet::new();
        for e in io(Dir::new(f))? {
            let e = io(e)?;
            let s = io(e.file_name().to_str())?;
            if matches!(s, "." | "..") {
                continue;
            }
            ok(names.len() < cap && names.insert(s.to_owned()))?;
        }
        Ok(names)
    }
    fn exact(&self, p: usize, n: &[&str]) -> W<()> {
        ok(self.names(p, n.len())? == n.iter().map(|s| s.to_string()).collect())
    }
}
/// Used only to reopen our own O_PATH descriptor as read-only AFTER its type has
/// been proved regular. Avoids opening raced FIFOs/devices at repository names.
/// Verify kernel procfs, use numeric self pid and a pinned directory (not self symlink).
struct Proc(File);
impl Proc {
    fn new() -> W<Self> {
        let p: File = io(fs::open(
            "/proc",
            O::PATH | O::DIRECTORY | O::NOFOLLOW | O::CLOEXEC,
            Mode::empty(),
        ))?
        .into();
        ok(io(fs::fstatfs(&p))?.f_type == fs::PROC_SUPER_MAGIC)?;
        let pid = open_node(
            &p,
            OsStr::new(&process::getpid().as_raw_nonzero().get().to_string()),
            true,
            true,
        )?;
        Ok(Self(open_node(&pid, OsStr::new("fd"), true, true)?))
    }
    fn read(&self, n: &Node, cap: usize, deadline: Instant) -> W<Vec<u8>> {
        ok(Instant::now() < deadline
            && !n.dir
            && n.stamp.len > 0
            && n.stamp.len <= cap as u64
            && Stamp::read(&n.f)? == n.stamp)?;
        // The only symlink followed is the kernel's numeric link for our own held file.
        let mut f: File = io(fs::openat(
            &self.0,
            n.f.as_raw_fd().to_string().as_str(),
            O::CLOEXEC | O::NONBLOCK | O::NOCTTY | O::RDONLY | O::NOATIME,
            Mode::empty(),
        ))?
        .into();
        ok(Stamp::read(&f)? == n.stamp)?;
        let mut buf = vec![0; n.stamp.len as usize];
        for c in buf.chunks_mut(65536) {
            ok(Instant::now() < deadline)?;
            io(f.read_exact(c))?;
        }
        ok(io(f.read(&mut [0]))? == 0 && Stamp::read(&f)? == n.stamp)?;
        Ok(buf)
    }
}
pub struct SealedLoose {
    chain: Chain,
    root: usize,
    proc: Proc,
    head: String,
    slots: BTreeMap<String, (usize, String)>,
    expected_objects: usize,
    read: BTreeSet<String>,
    total: usize,
    deadline: Instant,
    failed: bool,
}
pub struct AdmittedGitSeal {
    chain: Chain,
    root: usize,
}
impl AdmittedGitSeal {
    /// No bytes read. Rebind each originally attested name (including canonical ancestry),
    /// check full file/dir stamps, then explicitly check policy and attribute absence.
    pub fn still_current(&self) -> bool {
        valid(&self.chain, self.root).is_ok()
    }
}
fn valid(c: &Chain, r: usize) -> W<()> {
    c.validate()?;
    c.absent(r, ".relaiignore")?;
    c.absent(r, ".gitattributes")
}
impl SealedLoose {
    // Five sealed objects is only a candidate for the exact single-leaf
    // empty-parent graph. The authenticated tree decoder still proves it.
    pub(super) fn single_added_leaf_candidate(&self) -> bool {
        self.expected_objects == 5
    }

    /// The trusted graph parser calls this lazily, never with an HTTP argument.
    /// Each OID once, starting at the independently attested tip. Any miss poisons this acquisition.
    pub fn get(&mut self, oid: &str) -> Option<Vec<u8>> {
        if self.failed {
            return None;
        }
        let r = self.get_inner(oid);
        if r.is_err() {
            self.failed = true
        }
        r.ok()
    }
    fn get_inner(&mut self, oid: &str) -> W<Vec<u8>> {
        ok(Instant::now() < self.deadline
            && (!self.read.is_empty() || oid == self.head)
            && !self.read.contains(oid))?;
        let (p, tail) = self.slots.get(oid).ok_or(Withheld)?;
        let node = self.chain.add(*p, tail, false)?;
        let max_total = (self.expected_objects - 4) * MAX_COMPRESSED + OBJECT_OVERHEAD;
        let cap = MAX_COMPRESSED.min(max_total.checked_sub(self.total).ok_or(Withheld)?);
        let compressed = self
            .proc
            .read(&self.chain.nodes[node], cap, self.deadline)?;
        self.total += compressed.len();
        self.read.insert(oid.into());
        Ok(compressed)
    }
    pub fn finish(self) -> W<AdmittedGitSeal> {
        ok(!self.failed
            && self.read.len() == self.expected_objects
            && Instant::now() < self.deadline)?;
        valid(&self.chain, self.root)?;
        Ok(AdmittedGitSeal {
            chain: self.chain,
            root: self.root,
        })
    }
}
fn preflight(head: &str, leaf: &str, policy: &Policy) -> W<()> {
    policy.admit(leaf)?;
    ok(hex(head, 40) && head.bytes().any(|c| c != b'0'))
}
/// Canonical absolute configured path, strictly checked from filesystem root. Input comes
/// only from the existing closed owner selection, including both externally pinned identities.
/// Cross-device mounts are allowed along configured ancestry, never within the repository.
pub fn capture_configured(
    root: &Path,
    head: &str,
    leaves: &[&str],
    expected_root: (u64, u64),
    expected_git: (u64, u64),
    policy: Policy,
) -> W<SealedLoose> {
    ok(matches!(leaves, [_] | [_, _])
        && !matches!(leaves, [one, two] if one.eq_ignore_ascii_case(two)))?;
    for leaf in leaves {
        preflight(head, leaf, &policy)?;
    }
    let raw = root.as_os_str().as_bytes();
    ok(raw.starts_with(b"/") && raw.len() <= 4096)?;
    let parts: Vec<_> = raw[1..].split(|b| *b == b'/').collect();
    ok(!parts.is_empty() && parts.len() <= MAX_ANCESTORS)?;
    for &p in &parts {
        component(OsStr::from_bytes(p))?;
    }
    let slash: File = io(fs::open(
        "/",
        O::PATH | O::DIRECTORY | O::NOFOLLOW | O::CLOEXEC,
        Mode::empty(),
    ))?
    .into();
    let mut c = Chain::new(slash)?;
    let mut idx = 0;
    for (i, p) in parts.iter().enumerate() {
        idx = c.node(idx, OsStr::from_bytes(p), true, i + 1 < parts.len(), false)?;
    }
    capture(c, idx, expected_root, expected_git, head, leaves)
}
fn branch(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        && s != "HEAD"
}
fn capture(
    mut c: Chain,
    root: usize,
    rid: (u64, u64),
    gid: (u64, u64),
    head: &str,
    leaves: &[&str],
) -> W<SealedLoose> {
    let maximum_objects = 4 + leaves.len() * 2;
    let deadline = Instant::now() + Duration::from_secs(4);
    ok(c.nodes[root].stamp.id() == rid)?;
    c.absent(root, ".gitattributes")?;
    c.absent(root, ".relaiignore")?;
    for leaf in leaves {
        c.add(root, leaf, false)?; // O_PATH, never opened for a read.
    }
    let gd = c.add(root, ".git", true)?;
    ok(c.nodes[gd].stamp.id() == gid)?;
    let ns = c.names(gd, STOCK.len())?;
    let stock = ns == STOCK.iter().map(|s| s.to_string()).collect();
    ok(stock || ns == MINIMAL.iter().map(|s| s.to_string()).collect())?;
    let proc = Proc::new()?;
    let cfg = c.add(gd, "config", false)?;
    let config = proc.read(&c.nodes[cfg], 1024, deadline)?;
    ok(config == if stock { STOCK_CONFIG } else { BASE_CONFIG })?;
    let h = c.add(gd, "HEAD", false)?;
    let hdr = proc.read(&c.nodes[h], 96, deadline)?;
    let b = io(std::str::from_utf8(&hdr))?
        .strip_prefix("ref: refs/heads/")
        .and_then(|x| x.strip_suffix('\n'))
        .ok_or(Withheld)?;
    ok(branch(b))?;
    c.add(gd, "index", false)?;
    c.add(gd, "COMMIT_EDITMSG", false)?;
    if stock {
        c.add(gd, "description", false)?;
        let br = c.add(gd, "branches", true)?;
        c.exact(br, &[])?;
        let hk = c.add(gd, "hooks", true)?;
        let entries = c.names(hk, HOOKS.len())?;
        for n in entries {
            ok(HOOKS.contains(&n.as_str()))?;
            c.add(hk, &n, false)?;
        }
        let inf = c.add(gd, "info", true)?;
        c.exact(inf, &["exclude"])?;
        c.add(inf, "exclude", false)?;
        let log = c.add(gd, "logs", true)?;
        c.exact(log, &["HEAD", "refs"])?;
        c.add(log, "HEAD", false)?;
        let lr = c.add(log, "refs", true)?;
        c.exact(lr, &["heads"])?;
        let lh = c.add(lr, "heads", true)?;
        c.exact(lh, &[b])?;
        c.add(lh, b, false)?;
    }
    let refs = c.add(gd, "refs", true)?;
    c.exact(refs, &["heads", "tags"])?;
    let tags = c.add(refs, "tags", true)?;
    c.exact(tags, &[])?;
    let heads = c.add(refs, "heads", true)?;
    c.exact(heads, &[b])?;
    let tip = c.add(heads, b, false)?;
    ok(proc.read(&c.nodes[tip], 41, deadline)? == format!("{head}\n").as_bytes())?;
    let objs = c.add(gd, "objects", true)?;
    let mut fans = c.names(objs, maximum_objects + 2)?;
    for name in ["pack", "info"] {
        ok(fans.remove(name))?;
        let d = c.add(objs, name, true)?;
        c.exact(d, &[])?;
    }
    let mut slots = BTreeMap::new();
    for name in fans {
        ok(hex(&name, 2))?;
        let d = c.add(objs, &name, true)?;
        let tails = c.names(d, maximum_objects)?;
        ok(!tails.is_empty())?;
        for tail in tails {
            ok(slots.len() < maximum_objects && hex(&tail, 38))?;
            slots.insert(format!("{name}{tail}"), (d, tail));
        }
    }
    let expected_objects = slots.len();
    ok((expected_objects == maximum_objects || (leaves.len() == 1 && expected_objects == 5))
        && slots.contains_key(head) && Instant::now() < deadline)?;
    valid(&c, root)?;
    Ok(SealedLoose {
        chain: c,
        root,
        proc,
        head: head.to_owned(),
        slots,
        expected_objects,
        read: BTreeSet::new(),
        total: 0,
        deadline,
        failed: false,
    })
}
