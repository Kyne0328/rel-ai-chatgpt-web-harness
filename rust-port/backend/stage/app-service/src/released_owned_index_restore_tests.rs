use super::*;
use crate::managed_live_tracked_blob::{GitSha1, RawSha256, decode_indexed_blob};
use crate::managed_tracked_index::read_index_v2;
use crate::released_owned_exact_edit::MutationEffect;
use flate2::{Compression, write::ZlibEncoder};
use sha1_smol::Sha1;
use std::{
    fs::{self, OpenOptions},
    io::Write as _,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};
use tempfile::TempDir;

const LEAF: &str = "only.txt";
const INDEXED: &[u8] = "The staged version B café\r\nraw worktree playback\r\n".as_bytes();
const WORKING: &[u8] = b"Unstaged current version C\nowner approved only these bytes\n";
const SIBLING: &[u8] = b"Stay outside the approved leaf\n";

fn git_sha(data: &[u8]) -> [u8; 20] {
    let mut h = Sha1::new();
    h.update(data);
    h.digest().bytes()
}

fn object_and_index(data: &[u8]) -> (Vec<u8>, Vec<u8>, [u8; 20]) {
    let mut preimage = format!("blob {}\0", data.len()).into_bytes();
    preimage.extend(data);
    let oid = git_sha(&preimage);
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(&preimage).unwrap();
    let loose = encoder.finish().unwrap();

    let mut record = [0_u8; 62];
    record[24..28].copy_from_slice(&0o100644_u32.to_be_bytes());
    record[40..60].copy_from_slice(&oid);
    let n = LEAF.len();
    record[60..62].copy_from_slice(&(n as u16).to_be_bytes());
    let mut index = b"DIRC\0\0\0\x02\0\0\0\x01".to_vec();
    index.extend(record);
    index.extend(LEAF.as_bytes());
    index.resize(index.len() + (8 - ((record.len() + n) % 8)), 0);
    index.extend(git_sha(&index));
    (loose, index, oid)
}

fn create(path: &Path, data: &[u8]) {
    let mut fd = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(path)
        .unwrap();
    fd.set_permissions(fs::Permissions::from_mode(0o644))
        .unwrap();
    fd.write_all(data).unwrap();
}

type EntryState = (u64, u64, u32, u64, i64, i64, i64, i64, Vec<u8>);
fn state(path: &Path) -> EntryState {
    let m = fs::symlink_metadata(path).unwrap();
    (
        m.dev(),
        m.ino(),
        m.mode(),
        m.nlink(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
        fs::read(path).unwrap(),
    )
}

struct Fixture {
    _dir: TempDir,
    parent: File,
    leaf: PathBuf,
    approved_file: File,
    index: PathBuf,
    stored: PathBuf,
    sibling: PathBuf,
    stable: StableIndex,
    blob: IndexedBlob,
    raw_index_hash: [u8; 32],
    stored_hash: [u8; 32],
    approved_current: [u8; 32],
    approved_indexed: [u8; 32],
}

impl Fixture {
    fn new(current: &[u8], indexed: &[u8]) -> Self {
        Self::with_worktree_mode(current, indexed, 0o644)
    }

    fn with_worktree_mode(current: &[u8], indexed: &[u8], mode: u32) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let parent = File::open(dir.path()).unwrap();
        let leaf = dir.path().join(LEAF);
        let sibling = dir.path().join("sibling.txt");
        let index = dir.path().join("fixture-index");
        let stored = dir.path().join("fixture-loose-object");
        let (loose, index_bytes, oid) = object_and_index(indexed);
        create(&leaf, current);
        fs::set_permissions(&leaf, fs::Permissions::from_mode(mode)).unwrap();
        create(&sibling, SIBLING);
        create(&index, &index_bytes);
        create(&stored, &loose);
        let approved_file = File::open(&leaf).unwrap();
        let stable = read_index_v2(&File::open(&index).unwrap(), LEAF).unwrap();
        let blob = decode_indexed_blob(&loose, GitSha1(oid), RawSha256(digest(indexed)))
            .ok()
            .unwrap();
        Self {
            _dir: dir,
            parent,
            leaf,
            approved_file,
            index,
            stored,
            sibling,
            stable,
            blob,
            raw_index_hash: digest(&index_bytes),
            stored_hash: digest(&loose),
            approved_current: digest(current),
            approved_indexed: digest(indexed),
        }
    }

    fn recheck(&self) -> bool {
        File::open(&self.index)
            .ok()
            .and_then(|fd| read_index_v2(&fd, LEAF).ok())
            .is_some_and(|read| read == self.stable)
            && fs::read(&self.stored)
                .ok()
                .is_some_and(|bytes| digest(&bytes) == self.stored_hash)
    }

    fn target<'a>(&'a self, recheck: &'a dyn Fn() -> bool) -> PinnedIndexRestore<'a> {
        PinnedIndexRestore {
            parent: &self.parent,
            approved_file: &self.approved_file,
            approved_leaf: LEAF,
            approved_current_sha256: self.approved_current,
            approved_index_sha256: self.raw_index_hash,
            approved_indexed_sha256: self.approved_indexed,
            stable_index: &self.stable,
            indexed_blob: &self.blob,
            recheck_index_blob_scope: recheck,
        }
    }

    fn names(&self) -> Vec<std::ffi::OsString> {
        let mut names: Vec<_> = fs::read_dir(self._dir.path())
            .unwrap()
            .map(|x| x.unwrap().file_name())
            .collect();
        names.sort_unstable();
        names
    }
}

#[test]
fn preview_unchanged_then_writes_exact_actual_indexed_bytes_only() {
    let fx = Fixture::new(WORKING, INDEXED);
    let existing = state(&fx.leaf);
    let (i, b, s, names) = (
        state(&fx.index),
        state(&fx.stored),
        state(&fx.sibling),
        fx.names(),
    );
    let scope = || fx.recheck();
    let target = fx.target(&scope);
    assert_eq!(
        restore_indexed(&target, RestorePhase::Preview),
        Ok(RestoreOutcome::Preview {
            would_restore: true,
            current_sha256: digest(WORKING),
            indexed_sha256: digest(INDEXED),
            indexed_bytes: INDEXED.len(),
        })
    );
    assert_eq!(existing, state(&fx.leaf));
    assert_eq!(names, fx.names());

    assert_eq!(
        restore_indexed(&target, RestorePhase::Apply),
        Ok(RestoreOutcome::Restored {
            old_sha256: digest(WORKING),
            new_sha256: digest(INDEXED),
            bytes: INDEXED.len(),
        })
    );
    let (dev, ino, mode, nlink, _, _, _, _, bytes) = state(&fx.leaf);
    assert_eq!(dev, existing.0);
    assert_ne!(ino, existing.1);
    assert_eq!((mode, nlink), (existing.2, 1));
    assert_eq!(bytes, INDEXED);
    assert_eq!(
        (i, b, s, names),
        (
            state(&fx.index),
            state(&fx.stored),
            state(&fx.sibling),
            fx.names()
        )
    );
    // No caller may refresh this consumed approval to the new file. Even
    // when invoked internally again it is tied to the old named inode.
    let error = restore_indexed(&target, RestorePhase::Apply).unwrap_err();
    assert_eq!(error.effect, MutationEffect::None);
}

#[test]
fn equal_current_is_verified_no_write_even_for_empty_text() {
    for both in [INDEXED, b""] {
        let fx = Fixture::new(both, both);
        let prior = (state(&fx.leaf), fx.names());
        let scope = || fx.recheck();
        let target = fx.target(&scope);
        assert_eq!(
            restore_indexed(&target, RestorePhase::Apply),
            Ok(RestoreOutcome::AlreadyMatches {
                sha256: digest(both),
                bytes: both.len()
            })
        );
        assert_eq!(
            restore_indexed(&target, RestorePhase::Preview),
            Ok(RestoreOutcome::Preview {
                would_restore: false,
                current_sha256: digest(both),
                indexed_sha256: digest(both),
                indexed_bytes: both.len(),
            })
        );
        assert_eq!(prior, (state(&fx.leaf), fx.names()));
    }
}

#[test]
fn stale_hash_exact_inode_and_index_pins_cannot_discard_newer_bytes() {
    let fx = Fixture::new(WORKING, INDEXED);
    let scope = || fx.recheck();
    let mut target = fx.target(&scope);
    target.approved_indexed_sha256[0] ^= 1;
    assert_eq!(
        restore_indexed(&target, RestorePhase::Apply)
            .unwrap_err()
            .effect,
        MutationEffect::None
    );
    let mut target = fx.target(&scope);
    target.approved_index_sha256[0] ^= 1;
    assert_eq!(
        restore_indexed(&target, RestorePhase::Apply)
            .unwrap_err()
            .effect,
        MutationEffect::None
    );
    let original = state(&fx.leaf);
    fs::write(&fx.leaf, b"changed after approval\n").unwrap();
    let new = state(&fx.leaf);
    assert_eq!(new.1, original.1); // Same inode, changed approved bytes.
    let refusal = restore_indexed(&fx.target(&scope), RestorePhase::Apply).unwrap_err();
    assert_eq!(
        (refusal.kind, refusal.effect),
        (EditFaultKind::StaleSource, MutationEffect::None)
    );
    assert_eq!(new, state(&fx.leaf));

    let sibling_name = fx._dir.path().join("replacement.txt");
    create(&sibling_name, WORKING);
    fs::rename(&sibling_name, &fx.leaf).unwrap(); // Same approved bytes, wrong inode.
    let substituted = state(&fx.leaf);
    assert_ne!(substituted.1, original.1);
    assert_eq!(
        restore_indexed(&fx.target(&scope), RestorePhase::Apply)
            .unwrap_err()
            .effect,
        MutationEffect::None
    );
    assert_eq!(substituted, state(&fx.leaf));
}

#[test]
fn lost_scope_before_or_after_publication_reports_distinct_effect() {
    let fx = Fixture::new(WORKING, INDEXED);
    let before = (state(&fx.leaf), fx.names());
    let absent = || false;
    let err = restore_indexed(&fx.target(&absent), RestorePhase::Apply).unwrap_err();
    assert_eq!(err.effect, MutationEffect::None);
    assert_eq!(before, (state(&fx.leaf), fx.names()));

    let invalidate_at_publication =
        || fx.recheck() && fs::read(&fx.leaf).ok().as_deref() == Some(WORKING);
    let err =
        restore_indexed(&fx.target(&invalidate_at_publication), RestorePhase::Apply).unwrap_err();
    assert_eq!(
        (err.kind, err.effect),
        (EditFaultKind::ScopeChanged, MutationEffect::Unknown)
    );
    assert_eq!(
        fs::read(&fx.leaf).unwrap(),
        INDEXED,
        "unknown is not an automatic rollback"
    );
    assert_eq!(fx.names(), before.1);
}

#[test]
fn ordinary_index_class_preserves_private_0600_and_refuses_executable() {
    let fresh = Fixture::with_worktree_mode(WORKING, INDEXED, 0o600);
    let scope = || fresh.recheck();
    let actual = restore_indexed(&fresh.target(&scope), RestorePhase::Apply);
    assert_eq!(
        actual,
        Ok(RestoreOutcome::Restored {
            old_sha256: digest(WORKING),
            new_sha256: digest(INDEXED),
            bytes: INDEXED.len(),
        })
    );
    let restored = state(&fresh.leaf);
    assert_eq!(restored.2 & 0o7777, 0o600);
    assert_eq!(restored.8, INDEXED);

    let exec = Fixture::with_worktree_mode(WORKING, INDEXED, 0o700);
    let original = state(&exec.leaf);
    let scope = || exec.recheck();
    let err = restore_indexed(&exec.target(&scope), RestorePhase::Apply).unwrap_err();
    assert_eq!(
        (err.kind, err.effect),
        (EditFaultKind::UnsupportedFile, MutationEffect::None)
    );
    assert_eq!(state(&exec.leaf), original);
}
