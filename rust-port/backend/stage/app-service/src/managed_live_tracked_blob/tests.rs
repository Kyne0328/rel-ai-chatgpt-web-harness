//! Detached tests on synthetic bytes and private fixture-only tree paths.
//! Caller must run a genuine tagged/Git-produced fixture separately.
use super::*;
use flate2::{Compression, write::ZlibEncoder};
use std::{cell::Cell, fs, io::Write, os::unix::fs::{PermissionsExt, symlink}, path::Path};

const LEAF: &str = "checklist.txt";
const BEFORE: &[u8] = b"one\r\ntwo\r\n";
const AFTER: &[u8] = b"one\r\nchanged\r\n";
const OBJ_EMPTY: GitSha1 = GitSha1([
    0xe6, 0x9d, 0xe2, 0x9b, 0xb2, 0xd1, 0xd6, 0x43, 0x4b, 0x8b,
    0x29, 0xae, 0x77, 0x5a, 0xd8, 0xc2, 0xe4, 0x8c, 0x53, 0x91,
]);

fn zlib(raw: &[u8], level: Compression) -> Vec<u8> {
    let mut out = ZlibEncoder::new(Vec::new(), level);
    out.write_all(raw).unwrap();
    out.finish().unwrap()
}

fn fixture_object(kind: &str, body: &[u8]) -> (GitSha1, Vec<u8>) {
    let mut raw = format!("{kind} {}\0", body.len()).into_bytes();
    raw.extend_from_slice(body);
    (sha1(&raw), zlib(&raw, Compression::default()))
}

#[test]
fn exact_git_object_supports_canonical_levels_plain_utf8_and_independent_digests() {
    let raw = b"blob 0\0";
    assert_eq!(sha1(raw), OBJ_EMPTY);
    for level in [Compression::none(), Compression::fast(), Compression::default(), Compression::best()] {
        let stored = zlib(raw, level);
        let matched = decode_indexed_blob(&stored, OBJ_EMPTY, sha256(b"")).unwrap();
        assert!(matched.bytes.is_empty());
        assert_eq!(matched.sha1, OBJ_EMPTY);
    }
    let (oid, stored) = fixture_object("blob", BEFORE);
    let matched = decode_indexed_blob(&stored, oid, sha256(BEFORE)).unwrap();
    assert_eq!(matched.bytes.as_slice(), BEFORE);
    assert_eq!(matched.sha256, sha256(BEFORE));
    assert!(decode_indexed_blob(&stored, oid, sha256(AFTER)).is_err());
    assert!(decode_indexed_blob(&stored, OBJ_EMPTY, sha256(BEFORE)).is_err());
}

#[test]
fn reject_wrong_format_kind_size_trailer_concatenation_and_nontext() {
    for raw in [b"blob 00\0".as_slice(), b"blob 1\0", b"blob +0\0", b"blob 0\0x",
        b"blob 1\0\x00", b"blob 1\0\xff", b"blob 1\0\x1b", b"blob 1\0\r",
        b"tree 0\0", b"commit 0\0", b"blob 0", b"blob 99999999999999999999999999999999\0"] {
        assert!(decode_indexed_blob(&zlib(raw, Compression::default()), sha1(raw), sha256(b"")).is_err());
    }
    let (oid, stored) = fixture_object("blob", BEFORE);
    let mut tail = stored.clone();
    tail.push(0);
    assert!(decode_indexed_blob(&tail, oid, sha256(BEFORE)).is_err());
    let mut joined = stored.clone();
    joined.extend_from_slice(&stored);
    assert!(decode_indexed_blob(&joined, oid, sha256(BEFORE)).is_err());
    let mut incorrect_check = stored.clone();
    *incorrect_check.last_mut().unwrap() ^= 1;
    assert!(decode_indexed_blob(&incorrect_check, oid, sha256(BEFORE)).is_err());
    let mut truncated = stored.clone();
    truncated.pop();
    assert!(decode_indexed_blob(&truncated, oid, sha256(BEFORE)).is_err());
    let body = vec![b'a'; MAX_BASELINE_BYTES + 1];
    let (oversized, compressed) = fixture_object("blob", &body);
    assert!(decode_indexed_blob(&compressed, oversized, sha256(&body)).is_err());
    assert!(decode_indexed_blob(&vec![0; MAX_COMPRESSED + 1], oid, sha256(BEFORE)).is_err());
}

fn private_dir(path: &Path) {
    fs::create_dir(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

fn private_file(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

fn tree_entry(tree: &mut Vec<u8>, mode: &str, label: &str, object: GitSha1) {
    tree.extend_from_slice(format!("{mode} {label}\0").as_bytes());
    tree.extend_from_slice(&object.0);
}

fn init_index(object: GitSha1) -> Vec<u8> {
    let mut data = b"DIRC\0\0\0\x02\0\0\0\x01".to_vec();
    let mut stat = [0; 40];
    stat[24..28].copy_from_slice(&0o100644_u32.to_be_bytes());
    data.extend_from_slice(&stat);
    data.extend_from_slice(&object.0);
    data.extend_from_slice(&(LEAF.len() as u16).to_be_bytes());
    data.extend_from_slice(LEAF.as_bytes());
    data.push(0);
    while (data.len() - 12) % 8 != 0 { data.push(0); }
    let checksum = sha1(&data);
    data.extend_from_slice(&checksum.0);
    data
}

fn loose(objects: &Path, oid: GitSha1, stored: &[u8]) -> std::path::PathBuf {
    let hex = hex_id(oid);
    let fanout = objects.join(&hex[..2]);
    if !fanout.exists() {
        private_dir(&fanout);
    }
    let file = fanout.join(&hex[2..]);
    private_file(&file, stored);
    file
}

fn true_owner() -> bool { true }

struct Fixture {
    dir: tempfile::TempDir,
    root: File,
    git: File,
    objects: File,
    index: StableIndex,
    blob: GitSha1,
    commit: GitSha1,
    tree: GitSha1,
    loose_path: std::path::PathBuf,
}

impl Fixture {
    fn install() -> Self {
        Self::install_with(BEFORE)
    }

    fn install_with(committed: &[u8]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
        let git = root.join(".git");
        let objects = git.join("objects");
        for folder in [&git, &objects, &objects.join("info"), &objects.join("pack"),
            &git.join("refs"), &git.join("refs/heads")] {
            private_dir(folder);
        }
        let (blob, stored) = fixture_object("blob", committed);
        let loose_path = loose(&objects, blob, &stored);
        let mut tree_bytes = Vec::new();
        tree_entry(&mut tree_bytes, "100644", LEAF, blob);
        tree_entry(&mut tree_bytes, "100644", "other.txt", GitSha1([3; 20]));
        let (tree, stored) = fixture_object("tree", &tree_bytes);
        loose(&objects, tree, &stored);
        let commit_bytes = format!("tree {}\nauthor Fixture <fixture@example.invalid> 123 +0000\ncommitter Fixture <fixture@example.invalid> 123 +0000\n\nSynthetic evidence\n", hex_id(tree));
        let (commit, stored) = fixture_object("commit", commit_bytes.as_bytes());
        loose(&objects, commit, &stored);
        private_file(&git.join("HEAD"), b"ref: refs/heads/main\n");
        private_file(&git.join("refs/heads/main"), format!("{}\n", hex_id(commit)).as_bytes());
        private_file(&git.join("index"), &init_index(blob));
        let index = read_index_v2(&File::open(git.join("index")).unwrap(), LEAF).unwrap();
        private_file(&root.join(LEAF), committed);
        // The unselected bytes are deliberately dirty and never opened. The
        // selected HEAD check reads no sibling object or worktree file.
        private_file(&root.join("other.txt"), b"unobserved sibling bytes\n");
        let root = File::open(root).unwrap();
        let git = File::open(git).unwrap();
        let objects = File::open(objects).unwrap();
        Self { dir, root, git, objects, index, blob, commit, tree, loose_path }
    }

    fn held(&self) -> HeldReview<'_> {
        HeldReview { root: &self.root, git: &self.git, objects: &self.objects,
            index: &self.index, current_owner: &true_owner }
    }

    fn expected(&self) -> ExpectedHead<'static> {
        ExpectedHead { branch: "main", commit: self.commit, tree: self.tree }
    }
}

fn contents(after: &[u8]) -> ExpectedContents {
    ExpectedContents { indexed_sha256: sha256(BEFORE), working_sha256: sha256(after) }
}

#[test]
fn rereads_currently_named_leaf_not_stale_writer_and_proves_optional_selected_head() {
    let f = Fixture::install();
    let old = File::open(f.dir.path().join(LEAF)).unwrap();
    let next = f.dir.path().join("next.txt");
    private_file(&next, AFTER);
    fs::rename(next, f.dir.path().join(LEAF)).unwrap();
    let mut stale = vec![0; BEFORE.len()];
    old.read_exact_at(&mut stale, 0).unwrap();
    assert_eq!(stale.as_slice(), BEFORE);
    let pair = read_pair(&f.held(), contents(AFTER), Some(f.expected())).unwrap();
    assert_eq!(pair.label, LEAF);
    assert_eq!(pair.baseline.bytes.as_slice(), BEFORE);
    assert_eq!(pair.baseline.sha1, f.blob);
    assert_eq!(pair.current.bytes.as_slice(), AFTER);
    assert_eq!(pair.current.sha1, blob_id(AFTER));
    assert_eq!(pair.current.sha256, sha256(AFTER));
    let head = pair.selected_head.unwrap();
    assert_eq!(head.branch, "main");
    assert_eq!(head.commit, f.commit);
    assert_eq!(head.tree, f.tree);
    assert!(read_pair(&f.held(), contents(BEFORE), None).is_err());
    assert!(read_pair(&f.held(), contents(AFTER), None).unwrap().selected_head.is_none());
}

#[test]
fn withhold_replaced_named_slots_redirects_wrong_head_alias_and_retired_owner() {
    for name in ["linked-leaf", "linked-object", "missing-loose", "replaced-index",
        "changed-reference", "packed-refs", "replacement-refs", "alternate", "late-owner"] {
        let f = Fixture::install();
        let root = f.dir.path();
        let mut held = f.held();
        let calls = Cell::new(0);
        let owner = || { calls.set(calls.get() + 1); calls.get() < 4 };
        match name {
            "linked-leaf" => {
                fs::remove_file(root.join(LEAF)).unwrap();
                symlink(root.join("other.txt"), root.join(LEAF)).unwrap();
            }
            "linked-object" => {
                fs::rename(&f.loose_path, root.join("ordinary-object-bytes")).unwrap();
                symlink(root.join("ordinary-object-bytes"), &f.loose_path).unwrap();
            }
            "missing-loose" => {
                fs::remove_file(&f.loose_path).unwrap();
                private_file(&root.join(".git/objects/pack/not-searched.pack"), b"fixture sentinel");
            }
            "replaced-index" => {
                private_file(&root.join("next-index"), &init_index(f.blob));
                fs::rename(root.join("next-index"), root.join(".git/index")).unwrap();
            }
            "changed-reference" => {
                private_file(&root.join(".git/refs/heads/main"), b"1111111111111111111111111111111111111111\n");
            }
            "packed-refs" => private_file(&root.join(".git/packed-refs"), b"no fallback\n"),
            "replacement-refs" => private_dir(&root.join(".git/refs/replace")),
            "alternate" => private_file(&root.join(".git/objects/info/alternates"), b"../outside\n"),
            "late-owner" => held.current_owner = &owner,
            _ => unreachable!(),
        }
        assert!(read_pair(&held, contents(BEFORE), Some(f.expected())).is_err(), "{name}");
    }
    let f = Fixture::install();
    let wrong_head = ExpectedHead { branch: "other", ..f.expected() };
    assert!(read_pair(&f.held(), contents(BEFORE), Some(wrong_head)).is_err());
}

#[test]
fn optional_tree_and_commit_do_not_read_the_wrong_revision_or_mode() {
    let mut accepted = Vec::new();
    tree_entry(&mut accepted, "100644", LEAF, OBJ_EMPTY);
    assert!(verify_root_tree(&accepted, LEAF, OBJ_EMPTY).is_ok());
    assert!(verify_root_tree(&accepted, LEAF, GitSha1([9; 20])).is_err());
    for mode in ["100755", "120000", "160000", "40000"] {
        let mut unsupported = Vec::new();
        tree_entry(&mut unsupported, mode, LEAF, OBJ_EMPTY);
        assert!(verify_root_tree(&unsupported, LEAF, OBJ_EMPTY).is_err());
    }
    let mut dup = accepted.clone();
    dup.extend_from_slice(&accepted);
    assert!(verify_root_tree(&dup, LEAF, OBJ_EMPTY).is_err());
    let extra = format!("tree {}\nparent {}\nauthor Fixture <fixture@example.invalid> 123 +0000\ncommitter Fixture <fixture@example.invalid> 123 +0000\n\nRefused\n", hex_id(OBJ_EMPTY), hex_id(OBJ_EMPTY));
    assert!(verify_root_commit(extra.as_bytes(), OBJ_EMPTY).is_err());
}

#[test]
fn restore_custody_uses_the_staged_not_head_blob_and_ignores_old_worktree_inode() {
    let f = Fixture::install();
    let root = f.dir.path();
    let (staged, stored) = fixture_object("blob", AFTER);
    assert_ne!(f.blob, staged);
    loose(&root.join(".git/objects"), staged, &stored);
    let index_path = root.join(".git/index");
    private_file(&index_path, &init_index(staged));
    let index = read_index_v2(&File::open(index_path).unwrap(), LEAF).unwrap();
    let held = || HeldReview { index: &index, ..f.held() };
    assert!(capture_indexed_restore(held(), sha256(BEFORE)).is_err());
    let capture = capture_indexed_restore(held(), sha256(AFTER)).unwrap();
    assert_eq!(capture.label(), LEAF);
    assert_eq!(capture.baseline().sha1, staged);
    assert_eq!(capture.baseline().sha256, sha256(AFTER));
    assert_eq!(capture.baseline().bytes.as_slice(), AFTER);
    assert!(read_pair(&held(), ExpectedContents {
        indexed_sha256: sha256(AFTER), working_sha256: sha256(BEFORE),
    }, Some(f.expected())).is_err(), "fixture must actually differ from HEAD");

    // Simulate controlled publication boundaries only; the custody itself
    // neither writes nor accepts a worktree pathname.
    let old = File::open(root.join(LEAF)).unwrap();
    let next = root.join("restore-tmp");
    private_file(&next, AFTER);
    capture.recheck().unwrap();
    fs::rename(&next, root.join(LEAF)).unwrap();
    assert_ne!(old.metadata().unwrap().ino(), File::open(root.join(LEAF)).unwrap().metadata().unwrap().ino());
    let mut stale = [0; BEFORE.len()];
    old.read_exact_at(&mut stale, 0).unwrap();
    assert_eq!(&stale, BEFORE);
    capture.recheck().unwrap();
}

#[test]
fn restore_custody_refuses_owner_and_pinned_metadata_drift_without_fallback() {
    for reason in ["same-index-bytes", "same-object-bytes", "fanout-replaced",
        "loose-missing", "changed-encoding", "alternate", "retired-owner"] {
        let f = Fixture::install();
        let root = f.dir.path();
        let active = Cell::new(true);
        let owner = || active.get();
        let capture = capture_indexed_restore(HeldReview {
            current_owner: &owner, ..f.held()
        }, sha256(BEFORE)).unwrap();
        capture.recheck().unwrap();
        match reason {
            "same-index-bytes" => {
                private_file(&root.join("next-index"), &init_index(f.blob));
                fs::rename(root.join("next-index"), root.join(".git/index")).unwrap();
            }
            "same-object-bytes" => {
                let compressed = fs::read(&f.loose_path).unwrap();
                private_file(&root.join("next-object"), &compressed);
                fs::rename(root.join("next-object"), &f.loose_path).unwrap();
            }
            "fanout-replaced" => {
                let fanout = f.loose_path.parent().unwrap();
                let compressed = fs::read(&f.loose_path).unwrap();
                fs::rename(fanout, root.join("previous-fanout")).unwrap();
                private_dir(fanout);
                private_file(&f.loose_path, &compressed);
            }
            "loose-missing" => {
                fs::remove_file(&f.loose_path).unwrap();
                private_file(&root.join(".git/objects/pack/no-fallback.pack"), b"unread sentinel");
            }
            "changed-encoding" => {
                let mut raw = format!("blob {}\0", BEFORE.len()).into_bytes();
                raw.extend_from_slice(BEFORE);
                let alternate = zlib(&raw, Compression::none());
                assert!(decode_indexed_blob(&alternate, f.blob, sha256(BEFORE)).is_ok());
                assert_ne!(alternate, fs::read(&f.loose_path).unwrap());
                private_file(&f.loose_path, &alternate);
            }
            "alternate" => private_file(&root.join(".git/objects/info/alternates"), b"unread sentinel"),
            "retired-owner" => active.set(false),
            _ => unreachable!(),
        }
        assert!(capture.recheck().is_err(), "{reason}");
    }
}

const STAGED_A: &[u8] = b"one\ncommitted line\nthree\n";
const STAGED_B: &[u8] = b"one\nstaged line\nthree\n";

fn stage_foreign_version(f: &Fixture, current: &[u8]) -> StableIndex {
    let root = f.dir.path();
    let (oid, stored) = fixture_object("blob", STAGED_B);
    assert_ne!(f.blob, oid);
    loose(&root.join(".git/objects"), oid, &stored);
    let index = root.join(".git/index");
    private_file(&index, &init_index(oid));
    private_file(&root.join(LEAF), current);
    read_index_v2(&File::open(index).unwrap(), LEAF).unwrap()
}

fn staged_expected(f: &Fixture) -> ExpectedStaged<'static> {
    ExpectedStaged {
        head: f.expected(), head_blob_sha1: f.blob,
        head_sha256: sha256(STAGED_A), indexed_sha256: sha256(STAGED_B),
    }
}

#[test]
fn staged_review_proves_only_exact_selected_head_to_index_with_matching_worktree() {
    let f = Fixture::install_with(STAGED_A);
    let index = stage_foreign_version(&f, STAGED_B);
    let held = || HeldReview { index: &index, ..f.held() };
    let capture = capture_staged_review(held(), staged_expected(&f)).unwrap();
    assert_eq!(capture.label(), LEAF);
    assert_eq!(capture.selected_head().branch, "main");
    assert_eq!(capture.selected_head().commit, f.commit);
    assert_eq!(capture.selected_head().tree, f.tree);
    assert_eq!(capture.head_blob().bytes.as_slice(), STAGED_A);
    assert_eq!(capture.head_blob().sha1, f.blob);
    assert_eq!(capture.head_blob().sha256, sha256(STAGED_A));
    assert_eq!(capture.indexed_blob().bytes.as_slice(), STAGED_B);
    assert_eq!(capture.indexed_blob().sha1, GitSha1(index.binding().blob_sha1()));
    assert_eq!(capture.indexed_blob().sha256, sha256(STAGED_B));
    capture.recheck().unwrap();
    assert!(read_pair(&held(), ExpectedContents {
        indexed_sha256: sha256(STAGED_B), working_sha256: sha256(STAGED_B),
    }, Some(f.expected())).is_err());

    let wrong_head = ExpectedStaged { head_blob_sha1: GitSha1([7; 20]), ..staged_expected(&f) };
    assert!(capture_staged_review(held(), wrong_head).is_err());
    let wrong_tree = ExpectedStaged { head: ExpectedHead { tree: GitSha1([8; 20]), ..f.expected() },
        ..staged_expected(&f) };
    assert!(capture_staged_review(held(), wrong_tree).is_err());
    let wrong_head_bytes = ExpectedStaged { head_sha256: sha256(b"unapproved content"),
        ..staged_expected(&f) };
    let wrong_indexed_bytes = ExpectedStaged { indexed_sha256: sha256(b"unapproved content"),
        ..staged_expected(&f) };
    assert!(capture_staged_review(held(), wrong_head_bytes).is_err());
    assert!(capture_staged_review(held(), wrong_indexed_bytes).is_err());
}

#[test]
fn staged_review_withholds_staged_clean_or_distinct_worktree_not_proven_by_this_lane() {
    let f = Fixture::install_with(STAGED_A);
    assert!(capture_staged_review(f.held(), ExpectedStaged {
        indexed_sha256: sha256(STAGED_A), ..staged_expected(&f)
    }).is_err());
    let dirty = stage_foreign_version(&f, b"third working-leaf state\n");
    assert!(capture_staged_review(HeldReview { index: &dirty, ..f.held() },
        staged_expected(&f)).is_err());
}

#[test]
fn staged_review_refuses_drift_of_the_retained_named_slots_and_owner() {
    for reason in ["retired-owner", "named-head", "ref-slot", "index-slot",
        "head-loose", "indexed-loose", "worktree-content", "worktree-slot"] {
        let f = Fixture::install_with(STAGED_A);
        let root = f.dir.path();
        let index = stage_foreign_version(&f, STAGED_B);
        let active = Cell::new(true);
        let owner = || active.get();
        let capture = capture_staged_review(HeldReview {
            index: &index, current_owner: &owner, ..f.held()
        }, staged_expected(&f)).unwrap();
        let next = root.join("replacement-fixture");
        match reason {
            "retired-owner" => active.set(false),
            "named-head" => private_file(&root.join(".git/HEAD"), b"ref: refs/heads/other\n"),
            "ref-slot" => {
                private_file(&next, format!("{}\n", hex_id(f.commit)).as_bytes());
                fs::rename(&next, root.join(".git/refs/heads/main")).unwrap();
            }
            "index-slot" => {
                private_file(&next, &init_index(GitSha1(index.binding().blob_sha1())));
                fs::rename(&next, root.join(".git/index")).unwrap();
            }
            "head-loose" => {
                fs::remove_file(&f.loose_path).unwrap();
                private_file(&root.join(".git/objects/pack/no-fallback.pack"), b"unread sentinel");
            }
            "indexed-loose" => {
                let hex = hex_id(GitSha1(index.binding().blob_sha1()));
                let object = root.join(".git/objects").join(&hex[..2]).join(&hex[2..]);
                let exact = fs::read(&object).unwrap();
                private_file(&next, &exact);
                fs::rename(&next, object).unwrap();
            }
            "worktree-content" => private_file(&root.join(LEAF), b"different worktree content\n"),
            "worktree-slot" => {
                private_file(&next, STAGED_B);
                fs::rename(&next, root.join(LEAF)).unwrap();
            }
            _ => unreachable!(),
        }
        assert!(capture.recheck().is_err(), "{reason}");
    }
}
