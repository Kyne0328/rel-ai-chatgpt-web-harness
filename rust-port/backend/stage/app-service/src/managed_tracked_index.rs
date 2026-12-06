//! One tracked-file baseline from an independently admitted local Git index.
//!
//! Pure parsing never resolves a name. The Linux adapter receives an already
//! pinned ordinary index descriptor. Neither one discovers `.git`, opens an
//! object or a worktree file, or authorizes a change. In particular, a caller
//! must separately prove a managed SHA-1 repository, the live index slot,
//! the exact leaf and owner, and rebind these before and after its operation.
use sha1_smol::Sha1;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub(crate) const MAX_INDEX_BYTES: usize = 128 * 1024;
pub(crate) const MAX_BASELINE_BYTES: usize = 64 * 1024;
const MAX_ENTRIES: usize = 128;
const MAX_LABEL_BYTES: usize = 256;
const MAX_COMPONENT_BYTES: usize = 64;
const MAX_COMPONENTS: usize = 8;
const MAX_TREE_BYTES: usize = 16 * 1024;
const INDEX_HEADER: usize = 12;
const INDEX_TRAILER: usize = 20;
const RECORD_HEADER: usize = 62;
const ORDINARY: u32 = 0o100644;
const EXECUTABLE: u32 = 0o100755;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Withheld;

type Result<T> = std::result::Result<T, Withheld>;

fn require(allowed: bool) -> Result<()> {
    if allowed { Ok(()) } else { Err(Withheld) }
}

fn sha1(body: &[u8]) -> [u8; 20] {
    let mut sha = Sha1::new();
    sha.update(body);
    sha.digest().bytes()
}

fn sha256(body: &[u8]) -> [u8; 32] {
    Sha256::digest(body).into()
}

fn word(input: &[u8], start: usize) -> Result<u32> {
    let end = start.checked_add(4).ok_or(Withheld)?;
    let bytes = input.get(start..end).ok_or(Withheld)?;
    Ok(u32::from_be_bytes(bytes.try_into().map_err(|_| Withheld)?))
}

fn component(label: &[u8]) -> bool {
    !label.is_empty()
        && label.len() <= MAX_COMPONENT_BYTES
        && label != b"."
        && label != b".."
        && !label.eq_ignore_ascii_case(b".git")
        && label
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(byte))
}

fn canonical_index_label(label: &[u8]) -> bool {
    !label.is_empty()
        && label.len() <= MAX_LABEL_BYTES
        && label.split(|byte| *byte == b'/').count() <= MAX_COMPONENTS
        && label.split(|byte| *byte == b'/').all(component)
}

fn eligible_target(label: &str) -> bool {
    canonical_index_label(label.as_bytes())
        && !label.split('/').any(|part| part.starts_with('.'))
        && crate::released_read::ordinary(label)
}

/// This contains no potentially unrelated index labels, stat data or bytes.
/// Index and record hashes bind the exact stored stream, including any cache
/// sidecar and stat-cache values. The latter are not filesystem evidence.
#[derive(Clone, Eq, PartialEq)]
pub(crate) struct IndexBinding {
    label: String,
    blob_sha1: [u8; 20],
    exact_entry_sha256: [u8; 32],
    full_index_sha256: [u8; 32],
}

impl IndexBinding {
    pub(crate) fn label(&self) -> &str {
        &self.label
    }

    pub(crate) fn blob_sha1(&self) -> [u8; 20] {
        self.blob_sha1
    }

    pub(crate) fn exact_entry_sha256(&self) -> [u8; 32] {
        self.exact_entry_sha256
    }

    pub(crate) fn full_index_sha256(&self) -> [u8; 32] {
        self.full_index_sha256
    }

    /// Verify only raw byte equality to the indexed content identity. The
    /// caller already owns and has read the exact file. This performs no Git
    /// attributes, EOL, conversion or filters; do not blame a mismatch on a
    /// dirty tree or learn a baseline by transforming the bytes. Before/after
    /// writing, the *index* should remain the same, while the intended edited
    /// file gets its own independently computed expected SHA-256.
    pub(crate) fn verify_worktree_before(&self, body: &[u8]) -> Result<[u8; 32]> {
        require(body.len() <= MAX_BASELINE_BYTES && !body.contains(&0))?;
        let text = std::str::from_utf8(body).map_err(|_| Withheld)?;
        require(!text.char_indices().any(|(i, c)| {
            c.is_control()
                && !matches!(c, '\t' | '\n')
                && !(c == '\r' && body.get(i + 1) == Some(&b'\n'))
        }))?;
        let mut blob = Sha1::new();
        blob.update(format!("blob {}\0", body.len()).as_bytes());
        blob.update(body);
        require(blob.digest().bytes() == self.blob_sha1)?;
        Ok(sha256(body))
    }
}

/// Parse the finite version-2 SHA-1 subset. Verify the complete SHA-1 trailer
/// before consuming record data, and require a canonical exact byte match.
/// The externally established SHA-1 repository format is not inferred from a
/// digest or file length, and the trailing checksum is not an authorization.
pub(crate) fn parse_index_v2(input: &[u8], exact_owner_label: &str) -> Result<IndexBinding> {
    require(eligible_target(exact_owner_label))?;
    require((INDEX_HEADER + INDEX_TRAILER..=MAX_INDEX_BYTES).contains(&input.len()))?;
    let (data, trailer) = input.split_at(input.len() - INDEX_TRAILER);
    require(data.get(..4) == Some(&b"DIRC"[..]) && word(data, 4)? == 2)?;
    let count = word(data, 8)? as usize;
    require((1..=MAX_ENTRIES).contains(&count))?;
    require(sha1(data).as_slice() == trailer)?;

    let mut cursor = INDEX_HEADER;
    let mut previous: Option<&[u8]> = None;
    let mut labels: BTreeSet<&[u8]> = BTreeSet::new();
    let mut folded: BTreeSet<Vec<u8>> = BTreeSet::new();
    let mut folded_directories: BTreeSet<Vec<u8>> = BTreeSet::new();
    let mut selected = None;
    for _ in 0..count {
        let header_end = cursor.checked_add(RECORD_HEADER).ok_or(Withheld)?;
        let header = data.get(cursor..header_end).ok_or(Withheld)?;
        let mode = word(header, 24)?;
        // The high nibble includes stage, extended, and assume-valid. A v2
        // entry with extended bits cannot supply a trusted ordinary baseline;
        // this also rules out accepting v3 intent-to-add/skip-worktree data.
        let flags = u16::from_be_bytes([header[60], header[61]]);
        require(flags & 0xf000 == 0 && matches!(mode, ORDINARY | EXECUTABLE))?;
        let length = usize::from(flags & 0x0fff);
        require((1..=MAX_LABEL_BYTES).contains(&length))?;
        let end_label = header_end.checked_add(length).ok_or(Withheld)?;
        let label = data.get(header_end..end_label).ok_or(Withheld)?;
        require(canonical_index_label(label) && previous.is_none_or(|old| old < label))?;
        // D/F conflicts and byte or case collisions cannot be treated as a
        // unique stage-zero baseline. Only validate names; never walk them.
        let downcase: Vec<_> = label.iter().map(u8::to_ascii_lowercase).collect();
        require(!folded_directories.contains(downcase.as_slice()))?;
        for (offset, byte) in label.iter().enumerate() {
            if *byte == b'/' {
                require(!labels.contains(&label[..offset])
                    && !folded.contains(&downcase[..offset]))?;
                folded_directories.insert(downcase[..offset].to_vec());
            }
        }
        require(labels.insert(label) && folded.insert(downcase))?;

        // Padding is relative to this entry, not to the absolute file offset.
        // There are one through eight NUL bytes, including the terminator.
        let pad = 8 - (RECORD_HEADER + length) % 8;
        let end = end_label.checked_add(pad).ok_or(Withheld)?;
        require(data.get(end_label..end).is_some_and(|p| p.iter().all(|b| *b == 0)))?;
        let object: [u8; 20] = header[40..60].try_into().map_err(|_| Withheld)?;
        require(object.iter().any(|b| *b != 0))?;
        if label == exact_owner_label.as_bytes() {
            require(mode == ORDINARY && selected.is_none())?;
            selected = Some((object, sha256(&data[cursor..end])));
        }
        previous = Some(label);
        cursor = end;
    }
    extensions(data.get(cursor..).ok_or(Withheld)?, count)?;
    let (blob_sha1, exact_entry_sha256) = selected.ok_or(Withheld)?;
    Ok(IndexBinding {
        label: exact_owner_label.to_owned(),
        blob_sha1,
        exact_entry_sha256,
        full_index_sha256: sha256(input),
    })
}

fn extensions(data: &[u8], entries: usize) -> Result<()> {
    if data.is_empty() {
        return Ok(());
    }
    // A single bounded optional cache-tree extension is the only allowance.
    // All split/sparse/recovery/cache variants, unknown IDs and repeated or
    // trailing extensions are refused, even when Git itself could skip them.
    require(data.get(..4) == Some(&b"TREE"[..]))?;
    let length = word(data, 4)? as usize;
    require((1..=MAX_TREE_BYTES).contains(&length) && data.len() == length + 8)?;
    validate_cache_tree(&data[8..], entries)
}

fn small_decimal(data: &[u8], limit: usize) -> Result<usize> {
    require(!data.is_empty() && (data.len() == 1 || data[0] != b'0'))?;
    let mut value = 0usize;
    for &byte in data {
        require(byte.is_ascii_digit())?;
        value = value.checked_mul(10).and_then(|n| n.checked_add(usize::from(byte - b'0')))
            .ok_or(Withheld)?;
        require(value <= limit)?;
    }
    Ok(value)
}

/// Check cache framing and visit bounds only; its OIDs and entry counts
/// provide no proof about the root, objects, include set, HEAD, or this leaf.
fn validate_cache_tree(mut data: &[u8], entries: usize) -> Result<()> {
    let mut children_left = vec![1usize];
    let mut nodes = 0usize;
    while let Some(remaining) = children_left.last_mut() {
        if *remaining == 0 {
            children_left.pop();
            continue;
        }
        *remaining -= 1;
        require(nodes <= MAX_ENTRIES && children_left.len() <= MAX_COMPONENTS + 1)?;
        let end = data.iter().position(|b| *b == 0).ok_or(Withheld)?;
        let name = &data[..end];
        if nodes == 0 {
            require(name.is_empty())?;
        } else {
            require(component(name))?;
        }
        nodes += 1;
        let header = &data[end + 1..];
        let newline = header.iter().position(|b| *b == b'\n').ok_or(Withheld)?;
        let start = header[..newline].iter().position(|b| *b == b' ').ok_or(Withheld)?;
        require(newline <= 12)?;
        let count = &header[..start];
        let children = small_decimal(&header[start + 1..newline], MAX_ENTRIES)?;
        require(nodes + children <= MAX_ENTRIES + 1)?;
        data = &header[newline + 1..];
        if count != b"-1" {
            small_decimal(count, entries)?;
            let oid = data.get(..INDEX_TRAILER).ok_or(Withheld)?;
            require(oid.iter().any(|b| *b != 0))?;
            data = &data[INDEX_TRAILER..];
        }
        if children != 0 {
            children_left.push(children);
        }
    }
    require(data.is_empty())
}

#[cfg(target_os = "linux")]
pub(crate) use pinned_reader::{StableIndex, read_index_v2};

#[cfg(target_os = "linux")]
mod pinned_reader {
    use super::{INDEX_HEADER, INDEX_TRAILER, IndexBinding, MAX_INDEX_BYTES, Result, Withheld,
        eligible_target, parse_index_v2, require};
    use std::{fs::File, os::unix::fs::{FileExt, MetadataExt}};

    #[derive(Clone, Eq, PartialEq)]
    struct IndexFileIdentity {
        dev: u64,
        inode: u64,
        uid: u32,
        gid: u32,
        mode: u32,
        nlink: u64,
        length: u64,
        mtime: i64,
        mtime_nsec: i64,
        ctime: i64,
        ctime_nsec: i64,
    }

    fn observed(file: &File) -> Result<IndexFileIdentity> {
        let m = file.metadata().map_err(|_| Withheld)?;
        require(m.is_file() && m.nlink() == 1 && m.mode() & 0o7022 == 0)?;
        require(((INDEX_HEADER + INDEX_TRAILER) as u64..=MAX_INDEX_BYTES as u64).contains(&m.len()))?;
        Ok(IndexFileIdentity { dev: m.dev(), inode: m.ino(), uid: m.uid(), gid: m.gid(),
            mode: m.mode(), nlink: m.nlink(), length: m.len(), mtime: m.mtime(),
            mtime_nsec: m.mtime_nsec(), ctime: m.ctime(), ctime_nsec: m.ctime_nsec() })
    }

    /// Compare equality across separately admitted current index slots in
    /// addition to the owner's root/alias/leaf checks. A detached old fd on
    /// its own is never permission and can remain readable after a rename.
    #[derive(Clone, Eq, PartialEq)]
    pub(crate) struct StableIndex {
        file: IndexFileIdentity,
        binding: IndexBinding,
    }

    impl StableIndex {
        pub(crate) fn binding(&self) -> &IndexBinding {
            &self.binding
        }
    }

    fn read_exact_at(file: &File, mut target: &mut [u8], mut offset: u64) -> Result<()> {
        while !target.is_empty() {
            let count = file.read_at(target, offset).map_err(|_| Withheld)?;
            require(count > 0)?;
            target = &mut target[count..];
            offset += count as u64;
        }
        Ok(())
    }

    fn exact_eof(file: &File, at: u64) -> Result<()> {
        require(file.read_at(&mut [0], at).map_err(|_| Withheld)? == 0)
    }

    /// Consume no path and no ambient grant. The caller has already opened
    /// the currently named index as an exact, private owner-approved file:
    /// no link, redirected Git dir, inherited config or racing writer. Offset
    /// reads do not alter the caller's cursor. Same bytes are witnessed twice.
    pub(crate) fn read_index_v2(file: &File, exact_owner_label: &str) -> Result<StableIndex> {
        require(eligible_target(exact_owner_label))?;
        let before = observed(file)?;
        let mut raw = vec![0; before.length as usize];
        read_exact_at(file, &mut raw, 0)?;
        exact_eof(file, before.length)?;
        require(observed(file)? == before)?;
        let binding = parse_index_v2(&raw, exact_owner_label)?;
        let mut probe = [0; 8192];
        for (i, known) in raw.chunks(probe.len()).enumerate() {
            let checked = &mut probe[..known.len()];
            read_exact_at(file, checked, (i * 8192) as u64)?;
            require(checked == known)?;
        }
        exact_eof(file, before.length)?;
        require(observed(file)? == before)?;
        Ok(StableIndex { file: before, binding })
    }
}

#[cfg(test)]
mod tests;
