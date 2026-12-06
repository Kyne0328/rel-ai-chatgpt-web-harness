//! Read evidence only, underneath an independently admitted managed owner.
//! No tool request, ambient Git, previous writer fd, ref enumeration, pack
//! fallback, tree traversal or object discovery. See INTEGRATION.md.
#![cfg(target_os = "linux")]

use crate::managed_tracked_index::{MAX_BASELINE_BYTES, StableIndex, read_index_v2};
use flate2::{Decompress, FlushDecompress, Status};
use rustix::fs::{AtFlags, Mode, OFlags, ResolveFlags, openat2, statat};
use sha1_smol::Sha1;
use sha2::{Digest, Sha256};
use std::{fs::File, os::fd::AsRawFd, os::unix::fs::{FileExt, MetadataExt}};

const MAX_COMPRESSED: usize = 80 * 1024;
const MAX_OBJECT_HEADER: usize = 32;
const MAX_ROOT_TREE: usize = 16 * 1024;
const MAX_TREE_ENTRIES: usize = 128;
const MAX_COMMIT: usize = 4096;
const MAX_MARKER: usize = 96;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Withheld;
type Result<T> = std::result::Result<T, Withheld>;

fn require(ok: bool) -> Result<()> {
    if ok { Ok(()) } else { Err(Withheld) }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct GitSha1(pub(crate) [u8; 20]);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RawSha256(pub(crate) [u8; 32]);

fn sha1(bytes: &[u8]) -> GitSha1 {
    let mut h = Sha1::new();
    h.update(bytes);
    GitSha1(h.digest().bytes())
}

fn sha256(bytes: &[u8]) -> RawSha256 {
    RawSha256(Sha256::digest(bytes).into())
}

fn zlib_adler(bytes: &[u8]) -> [u8; 4] {
    let (mut a, mut b) = (1_u32, 0_u32);
    for &byte in bytes {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    ((b << 16) | a).to_be_bytes()
}

fn hex_id(id: GitSha1) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut hex = String::with_capacity(40);
    for byte in id.0 {
        hex.push(char::from(HEX[(byte >> 4) as usize]));
        hex.push(char::from(HEX[(byte & 15) as usize]));
    }
    hex
}

#[derive(Clone, Copy)]
enum Kind {
    Blob,
    Commit,
    Tree,
}

impl Kind {
    fn prefix(self) -> &'static [u8] {
        match self {
            Self::Blob => b"blob ",
            Self::Commit => b"commit ",
            Self::Tree => b"tree ",
        }
    }

    fn max(self) -> usize {
        match self {
            Self::Blob => MAX_BASELINE_BYTES,
            Self::Commit => MAX_COMMIT,
            Self::Tree => MAX_ROOT_TREE,
        }
    }
}

/// Git writes one zlib member, not raw deflate, gzip, a preset-dictionary
/// stream or concatenated members. Check exact stream consumption and the
/// library-validated trailer, not a particular encoder compression level.
fn unpack(stored: &[u8], expected: GitSha1, kind: Kind) -> Result<Vec<u8>> {
    require(expected.0.iter().any(|b| *b != 0))?;
    require((6..=MAX_COMPRESSED).contains(&stored.len())
        && stored[0] == 0x78 && matches!(stored[1], 0x01 | 0x5e | 0x9c | 0xda))?;
    let limit = kind.max() + MAX_OBJECT_HEADER;
    let mut decoded = Vec::with_capacity(limit);
    let mut decoder = Decompress::new(true);
    let mut into = [0_u8; 4096];
    loop {
        let from = decoder.total_in() as usize;
        let written = decoder.total_out() as usize;
        let cap = into.len().min(limit + 1 - decoded.len());
        let step = decoder.decompress(&stored[from..], &mut into[..cap], FlushDecompress::None)
            .map_err(|_| Withheld)?;
        let amount = decoder.total_out() as usize - written;
        require(decoded.len() + amount <= limit)?;
        decoded.extend_from_slice(&into[..amount]);
        if step == Status::StreamEnd {
            require(decoder.total_in() as usize == stored.len())?;
            break;
        }
        require(decoder.total_in() as usize != from || amount != 0)?;
    }
    let nul = decoded.iter().position(|b| *b == 0).ok_or(Withheld)?;
    require(nul < MAX_OBJECT_HEADER && decoded.len() - nul - 1 <= kind.max())?;
    let declared = decoded[..nul].strip_prefix(kind.prefix()).ok_or(Withheld)?;
    // Canonical decimal length must match exactly. No sign, leading zeros,
    // silence about junk, or overflow from a caller-provided integer.
    require(declared == (decoded.len() - nul - 1).to_string().as_bytes())?;
    require(zlib_adler(&decoded).as_slice() == &stored[stored.len() - 4..]
        && sha1(&decoded) == expected)?;
    Ok(decoded.split_off(nul + 1))
}

fn utf8_text(bytes: &[u8], limit: usize) -> Result<()> {
    require(bytes.len() <= limit)?;
    let text = std::str::from_utf8(bytes).map_err(|_| Withheld)?;
    require(!text.char_indices().any(|(i, ch)| {
        ch.is_control()
            && !matches!(ch, '\t' | '\n')
            && !(ch == '\r' && bytes.get(i + 1) == Some(&b'\n'))
    }))
}

fn blob_id(raw: &[u8]) -> GitSha1 {
    let mut h = Sha1::new();
    h.update(format!("blob {}\0", raw.len()).as_bytes());
    h.update(raw);
    GitSha1(h.digest().bytes())
}

pub(crate) struct IndexedBlob {
    pub(crate) bytes: Vec<u8>,
    pub(crate) sha1: GitSha1,
    pub(crate) sha256: RawSha256,
}

/// Pure, indexed content only. Expected digests come from trusted inputs,
/// not preview caches, the object header, or an MCP-supplied hash.
pub(crate) fn decode_indexed_blob(stored: &[u8], expected: GitSha1, owner_sha256: RawSha256)
    -> Result<IndexedBlob> {
    let bytes = unpack(stored, expected, Kind::Blob)?;
    utf8_text(&bytes, MAX_BASELINE_BYTES)?;
    require(sha256(&bytes) == owner_sha256)?;
    Ok(IndexedBlob { bytes, sha1: expected, sha256: owner_sha256 })
}

pub(crate) struct CurrentLeaf {
    pub(crate) bytes: Vec<u8>,
    pub(crate) sha1: GitSha1,
    pub(crate) sha256: RawSha256,
}

pub(crate) struct ExpectedContents {
    pub(crate) indexed_sha256: RawSha256,
    pub(crate) working_sha256: RawSha256,
}

/// A separately owner-selected optional root-commit fact; no inferred or
/// arbitrary ref names or new commit/tree lookup from returned data.
pub(crate) struct ExpectedHead<'a> {
    pub(crate) branch: &'a str,
    pub(crate) commit: GitSha1,
    pub(crate) tree: GitSha1,
}

pub(crate) struct SelectedHead {
    pub(crate) branch: String,
    pub(crate) commit: GitSha1,
    pub(crate) tree: GitSha1,
}

pub(crate) struct TrackedPair {
    pub(crate) label: String,
    pub(crate) baseline: IndexedBlob,
    pub(crate) current: CurrentLeaf,
    pub(crate) selected_head: Option<SelectedHead>,
}

fn path_component(name: &str, allow_hidden: bool) -> bool {
    !name.is_empty() && name.len() <= 64 && name != "." && name != ".."
        && (allow_hidden || !name.starts_with('.'))
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

fn approved_label(label: &str) -> bool {
    path_component(label, false) && crate::released_read::ordinary(label)
}

fn branch_label(label: &str) -> bool {
    path_component(label, false) && !label.starts_with('-') && !label.ends_with('.')
        && !label.ends_with(".lock") && !label.contains("..")
}

#[derive(Clone, Eq, PartialEq)]
struct Stamp {
    dev: u64,
    ino: u64,
    uid: u32,
    gid: u32,
    mode: u32,
    nlink: u64,
    len: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
}

impl Stamp {
    fn of(file: &File) -> Result<Self> {
        let m = file.metadata().map_err(|_| Withheld)?;
        Ok(Self { dev: m.dev(), ino: m.ino(), uid: m.uid(), gid: m.gid(), mode: m.mode(),
            nlink: m.nlink(), len: m.len(), mtime: (m.mtime(), m.mtime_nsec()),
            ctime: (m.ctime(), m.ctime_nsec()) })
    }

    fn owned_private_dir(&self, owner: u32, dev: u64) -> bool {
        self.uid == owner && self.dev == dev && self.mode == (libc::S_IFDIR | 0o700)
    }

    fn owned_ordinary(&self, owner: u32, dev: u64, cap: usize) -> bool {
        self.uid == owner && self.dev == dev && self.nlink == 1 && self.len <= cap as u64
            && self.mode & libc::S_IFMT == libc::S_IFREG && self.mode & 0o7133 == 0
    }
}

fn open_node(parent: &File, name: &str, dir: bool) -> Result<File> {
    require(path_component(name, true))?;
    let bits = if dir { OFlags::DIRECTORY } else { OFlags::empty() };
    openat2(parent, name, OFlags::PATH | OFlags::CLOEXEC | OFlags::NOFOLLOW | bits, Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_MAGICLINKS | ResolveFlags::NO_SYMLINKS
        | ResolveFlags::NO_XDEV).map(File::from).map_err(|_| Withheld)
}

fn absent(parent: &File, name: &str) -> bool {
    path_component(name, true) && matches!(statat(parent, name, AtFlags::SYMLINK_NOFOLLOW),
        Err(rustix::io::Errno::NOENT))
}

struct Directory {
    file: File,
    stamp: Stamp,
}

impl Directory {
    fn capture(parent: &File, name: &str, owner: u32, dev: u64) -> Result<Self> {
        let file = open_node(parent, name, true)?;
        let stamp = Stamp::of(&file)?;
        require(stamp.owned_private_dir(owner, dev))?;
        Ok(Self { file, stamp })
    }

    fn current(&self, parent: &File, name: &str) -> Result<()> {
        require(Stamp::of(&self.file)? == self.stamp
            && Stamp::of(&open_node(parent, name, true)?)? == self.stamp)
    }
}

struct FileSlot {
    file: File,
    stamp: Stamp,
}

impl FileSlot {
    fn capture(parent: &File, name: &str, owner: u32, dev: u64, cap: usize) -> Result<Self> {
        // Verify ordinary regular file before opening a readable fd so a
        // FIFO, socket, device, symlink or mount cannot be opened for I/O.
        let checked = open_node(parent, name, false)?;
        let stamp = Stamp::of(&checked)?;
        require(stamp.owned_ordinary(owner, dev, cap))?;
        let file = File::open(format!("/proc/self/fd/{}", checked.as_raw_fd()))
            .map_err(|_| Withheld)?;
        require(Stamp::of(&file)? == stamp)?;
        let result = Self { file, stamp };
        result.current(parent, name)?;
        Ok(result)
    }

    fn current(&self, parent: &File, name: &str) -> Result<()> {
        require(Stamp::of(&self.file)? == self.stamp
            && Stamp::of(&open_node(parent, name, false)?)? == self.stamp)
    }

    fn twice(&self, parent: &File, name: &str) -> Result<Vec<u8>> {
        self.current(parent, name)?;
        let mut bytes = vec![0; self.stamp.len as usize];
        self.file.read_exact_at(&mut bytes, 0).map_err(|_| Withheld)?;
        self.eof()?;
        require(Stamp::of(&self.file)? == self.stamp)?;
        let mut probe = [0; 8192];
        for (i, known) in bytes.chunks(probe.len()).enumerate() {
            let checked = &mut probe[..known.len()];
            self.file.read_exact_at(checked, (i * 8192) as u64).map_err(|_| Withheld)?;
            require(&*checked == known)?;
        }
        self.eof()?;
        self.current(parent, name)?;
        Ok(bytes)
    }

    fn eof(&self) -> Result<()> {
        require(self.file.read_at(&mut [0], self.stamp.len).map_err(|_| Withheld)? == 0)
    }
}

struct LooseSlot {
    hex: String,
    dir: Directory,
    file: FileSlot,
}

impl LooseSlot {
    fn capture(objects: &File, oid: GitSha1, owner: u32, dev: u64) -> Result<Self> {
        require(oid.0.iter().any(|b| *b != 0))?;
        let hex = hex_id(oid);
        let dir = Directory::capture(objects, &hex[..2], owner, dev)?;
        let file = FileSlot::capture(&dir.file, &hex[2..], owner, dev, MAX_COMPRESSED)?;
        Ok(Self { hex, dir, file })
    }

    fn twice(&self) -> Result<Vec<u8>> {
        self.file.twice(&self.dir.file, &self.hex[2..])
    }

    fn current(&self, objects: &File) -> Result<()> {
        self.dir.current(objects, &self.hex[..2])?;
        self.file.current(&self.dir.file, &self.hex[2..])
    }
}

/// These inputs are already privately admitted in the same managed owner
/// scope. No argument from the tools/HTTP/renderer may construct this value.
/// Scope witness must keep the exact held generation, private ownership,
/// config/SHA-1 proof, and cooperating-root exclusion alive throughout.
pub(crate) struct HeldReview<'a> {
    pub(crate) root: &'a File,
    pub(crate) git: &'a File,
    pub(crate) objects: &'a File,
    pub(crate) index: &'a StableIndex,
    pub(crate) current_owner: &'a dyn Fn() -> bool,
}

struct Fence {
    root: Stamp,
    git: Stamp,
    objects: Stamp,
}

impl Fence {
    fn bind(held: &HeldReview<'_>) -> Result<Self> {
        require((held.current_owner)())?;
        // SAFETY: reads only the current process identity.
        let euid = unsafe { libc::geteuid() };
        let root = Stamp::of(held.root)?;
        let git = Stamp::of(held.git)?;
        let objects = Stamp::of(held.objects)?;
        require(root.owned_private_dir(euid, root.dev) && git.owned_private_dir(euid, root.dev)
            && objects.owned_private_dir(euid, root.dev))?;
        Ok(Self { root, git, objects })
    }

    fn check(&self, held: &HeldReview<'_>) -> Result<()> {
        require((held.current_owner)())?;
        require(Stamp::of(held.root)? == self.root && Stamp::of(held.git)? == self.git
            && Stamp::of(held.objects)? == self.objects)?;
        require(Stamp::of(&open_node(held.root, ".git", true)?)? == self.git
            && Stamp::of(&open_node(held.git, "objects", true)?)? == self.objects)?;
        require(absent(held.git, "commondir") && absent(held.git, "index.lock")
            && absent(held.git, "config.worktree"))?;
        let info = Directory::capture(held.objects, "info", self.root.uid, self.root.dev)?;
        require(absent(&info.file, "alternates") && absent(&info.file, "http-alternates"))?;
        info.current(held.objects, "info")?;
        let index = FileSlot::capture(held.git, "index", self.root.uid, self.root.dev, 128 * 1024)?;
        let actual = read_index_v2(&index.file, held.index.binding().label()).map_err(|_| Withheld)?;
        index.current(held.git, "index")?;
        require(&actual == held.index && (held.current_owner)())
    }
}

/// Capture a selected working-file review without depending on old inode or
/// cached preview bytes. A changed working leaf is normal, but name slots,
/// supplied current content hash, baseline and independently held scope may
/// not change during capture. An optional requested HEAD proof cannot fall
/// back to less evidence or fabricate a successfully resolved branch.
pub(crate) fn read_pair(held: &HeldReview<'_>, expected: ExpectedContents, head: Option<ExpectedHead<'_>>)
    -> Result<TrackedPair> {
    let label = held.index.binding().label();
    require(approved_label(label))?;
    let fence = Fence::bind(held)?;
    fence.check(held)?;
    let euid = fence.root.uid;
    let dev = fence.root.dev;
    let oid = GitSha1(held.index.binding().blob_sha1());
    let object = LooseSlot::capture(held.objects, oid, euid, dev)?;
    let baseline = decode_indexed_blob(&object.twice()?, oid, expected.indexed_sha256)?;
    // Pin and read the currently named leaf now, never an earlier writer fd.
    let leaf = FileSlot::capture(held.root, label, euid, dev, MAX_BASELINE_BYTES)?;
    let bytes = leaf.twice(held.root, label)?;
    utf8_text(&bytes, MAX_BASELINE_BYTES)?;
    require(sha256(&bytes) == expected.working_sha256)?;
    let current = CurrentLeaf { sha1: blob_id(&bytes), sha256: expected.working_sha256, bytes };
    let selected = match head {
        Some(known) => Some(HeadWitness::capture(held, &fence, known, label, oid)?),
        None => None,
    };
    object.current(held.objects)?;
    leaf.current(held.root, label)?;
    if let Some(witness) = &selected {
        witness.current(held)?;
    }
    fence.check(held)?;
    object.current(held.objects)?;
    leaf.current(held.root, label)?;
    if let Some(witness) = &selected {
        witness.current(held)?;
    }
    require((held.current_owner)())?;
    Ok(TrackedPair { label: label.to_owned(), baseline, current,
        selected_head: selected.map(|witness| witness.fact) })
}

/// Retain one staged blob for a separately authorized writer. The captured
/// owner predicate must revalidate the same private managed generation,
/// config, cooperating-root exclusion and named metadata/index. It must not
/// depend on the old worktree inode, bytes, or pre-publication directory times.
pub(crate) struct RestoreCapture<'a> {
    held: HeldReview<'a>,
    initial: Fence,
    label: String,
    object: LooseSlot,
    compressed: Vec<u8>,
    baseline: IndexedBlob,
}

impl RestoreCapture<'_> {
    pub(crate) fn label(&self) -> &str {
        &self.label
    }

    pub(crate) fn baseline(&self) -> &IndexedBlob {
        &self.baseline
    }

    /// Revalidate both before and after a deliberate publication. Compare
    /// full stamps *within* each fresh fence, but permit the approved regular
    /// leaf and sibling temp name to update the root's times and size between
    /// fences. All Git metadata identities and the object slot remain pinned.
    pub(crate) fn recheck(&self) -> Result<()> {
        let now = Fence::bind(&self.held)?;
        let a = &self.initial.root;
        let b = &now.root;
        require((a.dev, a.ino, a.uid, a.gid, a.mode, a.nlink)
                == (b.dev, b.ino, b.uid, b.gid, b.mode, b.nlink)
            && self.initial.git == now.git && self.initial.objects == now.objects)?;
        now.check(&self.held)?;
        self.object.current(self.held.objects)?;
        // Exact compression bytes (not just equivalent decoded text) must
        // match the initially decoded, owner-hash-verified object. Never
        // read a newly opened object or the former/current worktree leaf.
        require(self.object.twice()?.as_slice() == self.compressed.as_slice())?;
        self.finish_fence(&now)
    }

    fn finish_fence(&self, fence: &Fence) -> Result<()> {
        fence.check(&self.held)?;
        self.object.current(self.held.objects)?;
        require((self.held.current_owner)())
    }
}

/// Capture the exact loose blob named by the already admitted stage-zero
/// index and independently approved raw SHA-256. No HEAD condition: staged
/// bytes may legitimately differ from HEAD. This is raw content custody,
/// never general Git checkout/conversion/filter behavior.
pub(crate) fn capture_indexed_restore<'a>(
    held: HeldReview<'a>,
    expected_indexed_sha256: RawSha256,
) -> Result<RestoreCapture<'a>> {
    let label = held.index.binding().label().to_owned();
    require(approved_label(&label))?;
    let initial = Fence::bind(&held)?;
    initial.check(&held)?;
    let oid = GitSha1(held.index.binding().blob_sha1());
    let object = LooseSlot::capture(held.objects, oid, initial.root.uid, initial.root.dev)?;
    let compressed = object.twice()?;
    let baseline = decode_indexed_blob(&compressed, oid, expected_indexed_sha256)?;
    let captured = RestoreCapture { held, initial, label, object, compressed, baseline };
    captured.finish_fence(&captured.initial)?;
    Ok(captured)
}

// Optional literal local HEAD parity. No detached/packed ref, ref chain,
// parents, merge/symlink/nested trees, symbolic rewrite, or abbreviation
// evidence. The caller provides both exact object OIDs before any opens.
struct HeadWitness {
    fact: SelectedHead,
    head: FileSlot,
    refs: Directory,
    heads: Directory,
    reference: FileSlot,
    commit: LooseSlot,
    tree: LooseSlot,
}

impl HeadWitness {
    fn capture(held: &HeldReview<'_>, fence: &Fence, known: ExpectedHead<'_>, label: &str,
        indexed: GitSha1) -> Result<Self> {
        require(branch_label(known.branch) && absent(held.git, "packed-refs"))?;
        let (owner, dev) = (fence.root.uid, fence.root.dev);
        let head = FileSlot::capture(held.git, "HEAD", owner, dev, MAX_MARKER)?;
        require(head.twice(held.git, "HEAD")?.as_slice() == format!("ref: refs/heads/{}\n", known.branch).as_bytes())?;
        let refs = Directory::capture(held.git, "refs", owner, dev)?;
        require(absent(&refs.file, "replace"))?;
        let heads = Directory::capture(&refs.file, "heads", owner, dev)?;
        let reference = FileSlot::capture(&heads.file, known.branch, owner, dev, MAX_MARKER)?;
        require(reference.twice(&heads.file, known.branch)?.as_slice() == format!("{}\n", hex_id(known.commit)).as_bytes())?;
        let commit = LooseSlot::capture(held.objects, known.commit, owner, dev)?;
        let commit_body = unpack(&commit.twice()?, known.commit, Kind::Commit)?;
        verify_root_commit(&commit_body, known.tree)?;
        let tree = LooseSlot::capture(held.objects, known.tree, owner, dev)?;
        let tree_body = unpack(&tree.twice()?, known.tree, Kind::Tree)?;
        verify_root_tree(&tree_body, label, indexed)?;
        let witness = Self { fact: SelectedHead { branch: known.branch.to_owned(),
            commit: known.commit, tree: known.tree }, head, refs, heads, reference, commit, tree };
        witness.current(held)?;
        Ok(witness)
    }

    fn current(&self, held: &HeldReview<'_>) -> Result<()> {
        require(absent(held.git, "packed-refs"))?;
        self.head.current(held.git, "HEAD")?;
        self.refs.current(held.git, "refs")?;
        require(absent(&self.refs.file, "replace"))?;
        self.heads.current(&self.refs.file, "heads")?;
        self.reference.current(&self.heads.file, &self.fact.branch)?;
        self.commit.current(held.objects)?;
        self.tree.current(held.objects)
    }
}

/// One independently authorized HEAD version and stage-zero version of a
/// single exact ordinary leaf. The held index supplies the latter OID, not
/// the request. The managed owner also supplies both raw content SHA-256s.
pub(crate) struct ExpectedStaged<'a> {
    pub(crate) head: ExpectedHead<'a>,
    pub(crate) head_blob_sha1: GitSha1,
    pub(crate) head_sha256: RawSha256,
    pub(crate) indexed_sha256: RawSha256,
}

/// A distinct read-only fact, never accepted where a restore expects a
/// stage-zero IndexedBlob.
pub(crate) struct HeadBlob {
    pub(crate) bytes: Vec<u8>,
    pub(crate) sha1: GitSha1,
    pub(crate) sha256: RawSha256,
}

struct StagedLoose {
    slot: LooseSlot,
    compressed: Vec<u8>,
}

impl StagedLoose {
    fn capture(
        held: &HeldReview<'_>,
        fence: &Fence,
        oid: GitSha1,
        digest: RawSha256,
    ) -> Result<(Self, IndexedBlob)> {
        let slot = LooseSlot::capture(held.objects, oid, fence.root.uid, fence.root.dev)?;
        let compressed = slot.twice()?;
        let body = decode_indexed_blob(&compressed, oid, digest)?;
        Ok((Self { slot, compressed }, body))
    }

    fn recheck(&self, objects: &File) -> Result<()> {
        self.slot.current(objects)?;
        require(self.slot.twice()?.as_slice() == self.compressed.as_slice())?;
        self.slot.current(objects)
    }
}

/// A selected staged modification only: HEAD A differs from index B and
/// the currently named ordinary worktree leaf is exactly B. Retain its
/// slot and both historic object slots through the caller's projection.
pub(crate) struct StagedCapture<'a> {
    held: HeldReview<'a>,
    fence: Fence,
    label: String,
    head: HeadWitness,
    committed: HeadBlob,
    staged: IndexedBlob,
    committed_slot: StagedLoose,
    staged_slot: StagedLoose,
    worktree: FileSlot,
}

impl StagedCapture<'_> {
    pub(crate) fn label(&self) -> &str {
        &self.label
    }

    pub(crate) fn selected_head(&self) -> &SelectedHead {
        &self.head.fact
    }

    pub(crate) fn head_blob(&self) -> &HeadBlob {
        &self.committed
    }

    pub(crate) fn indexed_blob(&self) -> &IndexedBlob {
        &self.staged
    }

    /// No old worktree fd, HEAD mutation, arbitrary history lookup or
    /// workspace inventory. The existing owner callback must continue to
    /// prove exact managed owner/config and no attribute transforms.
    pub(crate) fn recheck(&self) -> Result<()> {
        let held = &self.held;
        self.fence.check(held)?;
        let head = &self.head;
        head.current(held)?;
        require(head.head.twice(held.git, "HEAD")?.as_slice()
            == format!("ref: refs/heads/{}\n", head.fact.branch).as_bytes()
            && head.reference.twice(&head.heads.file, &head.fact.branch)?.as_slice()
                == format!("{}\n", hex_id(head.fact.commit)).as_bytes())?;
        let commit = unpack(&head.commit.twice()?, head.fact.commit, Kind::Commit)?;
        verify_root_commit(&commit, head.fact.tree)?;
        let tree = unpack(&head.tree.twice()?, head.fact.tree, Kind::Tree)?;
        verify_root_tree(&tree, &self.label, self.committed.sha1)?;
        self.committed_slot.recheck(held.objects)?;
        self.staged_slot.recheck(held.objects)?;
        // Worktree bytes are read only to prove the selected status's blank
        // worktree column and are not part of the captured/rendered patch.
        require(self.worktree.twice(held.root, &self.label)?.as_slice()
            == self.staged.bytes.as_slice())?;
        self.fence.check(held)?;
        head.current(held)?;
        self.committed_slot.slot.current(held.objects)?;
        self.staged_slot.slot.current(held.objects)?;
        self.worktree.current(held.root, &self.label)?;
        require((held.current_owner)())
    }
}

/// Admit only A -> B for the exact selected regular 100644 path and only
/// when the same live selected worktree bytes are B. Reject staged-clean,
/// mixed worktree edits, mis-pinned refs/tree paths or other formats rather
/// than emitting an empty or mislabeled stock review. No Git is invoked.
pub(crate) fn capture_staged_review<'a>(
    held: HeldReview<'a>,
    expected: ExpectedStaged<'_>,
) -> Result<StagedCapture<'a>> {
    let label = held.index.binding().label().to_owned();
    let indexed_oid = GitSha1(held.index.binding().blob_sha1());
    require(approved_label(&label) && indexed_oid != expected.head_blob_sha1
        && expected.indexed_sha256 != expected.head_sha256)?;
    let fence = Fence::bind(&held)?;
    fence.check(&held)?;
    // An owner-supplied OID by itself cannot open an object: the verified
    // named HEAD/ref/commit/tree must first bind that OID to this exact leaf.
    let head = HeadWitness::capture(&held, &fence, expected.head, &label, expected.head_blob_sha1)?;
    let (committed_slot, committed) =
        StagedLoose::capture(&held, &fence, expected.head_blob_sha1, expected.head_sha256)?;
    let (staged_slot, staged) =
        StagedLoose::capture(&held, &fence, indexed_oid, expected.indexed_sha256)?;
    require(committed.bytes != staged.bytes)?;
    let committed = HeadBlob { bytes: committed.bytes, sha1: committed.sha1, sha256: committed.sha256 };
    let worktree = FileSlot::capture(held.root, &label, fence.root.uid, fence.root.dev, MAX_BASELINE_BYTES)?;
    let captured = StagedCapture {
        held, fence, label, head, committed, staged, committed_slot, staged_slot, worktree,
    };
    captured.recheck()?;
    Ok(captured)
}

fn verify_root_commit(body: &[u8], expected_tree: GitSha1) -> Result<()> {
    utf8_text(body, MAX_COMMIT)?;
    let text = std::str::from_utf8(body).map_err(|_| Withheld)?;
    let (head, message) = text.split_once("\n\n").ok_or(Withheld)?;
    let mut lines = head.split('\n');
    let tree_line = format!("tree {}", hex_id(expected_tree));
    require(lines.next() == Some(tree_line.as_str()))?;
    require(lines.next().is_some_and(|line| ordinary_identity(line, "author "))
        && lines.next().is_some_and(|line| ordinary_identity(line, "committer "))
        && lines.next().is_none() && !message.is_empty() && message.ends_with('\n'))
}

fn ordinary_identity(line: &str, role: &str) -> bool {
    let Some((name, address)) = line.strip_prefix(role).and_then(|x| x.split_once(" <")) else {
        return false;
    };
    let Some((address, when)) = address.split_once("> ") else { return false };
    let Some((epoch, zone)) = when.split_once(' ') else { return false };
    name.trim() == name && (1..=96).contains(&name.len())
        && name.bytes().all(|c| (32..127).contains(&c) && !matches!(c, b'<' | b'>'))
        && (1..=128).contains(&address.len())
        && address.bytes().all(|c| c.is_ascii_alphanumeric() || b"._+@-".contains(&c))
        && address.split_once('@').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && !b.contains('@'))
        && (1..=12).contains(&epoch.len()) && epoch.bytes().all(|c| c.is_ascii_digit())
        && (epoch == "0" || !epoch.starts_with('0'))
        && zone.len() == 5 && matches!(zone.as_bytes()[0], b'+' | b'-')
        && zone.as_bytes()[1..].iter().all(u8::is_ascii_digit)
        && &zone[1..3] <= "14" && &zone[3..5] < "60"
        && (&zone[1..3] != "14" || &zone[3..5] == "00")
}

fn verify_root_tree(mut body: &[u8], select: &str, target: GitSha1) -> Result<()> {
    require(approved_label(select))?;
    let mut previous: Option<&[u8]> = None;
    let mut casefold = std::collections::BTreeSet::new();
    let mut matched = false;
    let mut count = 0;
    while !body.is_empty() {
        count += 1;
        require(count <= MAX_TREE_ENTRIES)?;
        let plain = body.strip_prefix(b"100644 ");
        let item = plain.or_else(|| body.strip_prefix(b"100755 ")).ok_or(Withheld)?;
        let end = item.iter().position(|b| *b == 0).ok_or(Withheld)?;
        let name = &item[..end];
        let text = std::str::from_utf8(name).map_err(|_| Withheld)?;
        require(path_component(text, true) && !text.eq_ignore_ascii_case(".git")
            && previous.is_none_or(|p| p < name) && casefold.insert(text.to_ascii_lowercase()))?;
        let object = item.get(end + 1..end + 21).ok_or(Withheld)?;
        require(object.iter().any(|b| *b != 0))?;
        if name == select.as_bytes() {
            require(plain.is_some() && object == target.0.as_slice() && !matched)?;
            matched = true;
        }
        previous = Some(name);
        body = &item[end + 21..];
    }
    require(matched)
}

#[cfg(test)]
mod tests;
