//! Synthetic framing tests only. These do not replace a stock-CLI-produced
//! index oracle and must not be called on a user's workspace or Git store.
use super::*;

const EMPTY_BLOB: [u8; 20] = [
    0xe6, 0x9d, 0xe2, 0x9b, 0xb2, 0xd1, 0xd6, 0x43, 0x4b, 0x8b,
    0x29, 0xae, 0x77, 0x5a, 0xd8, 0xc2, 0xe4, 0x8c, 0x53, 0x91,
];

const EMPTY_SHA256: [u8; 32] = [
    0xe3, 0xb0, 0xc4, 0x42, 0x98, 0xfc, 0x1c, 0x14, 0x9a, 0xfb, 0xf4, 0xc8, 0x99, 0x6f, 0xb9, 0x24,
    0x27, 0xae, 0x41, 0xe4, 0x64, 0x9b, 0x93, 0x4c, 0xa4, 0x95, 0x99, 0x1b, 0x78, 0x52, 0xb8, 0x55,
];

struct Entry<'a> {
    label: &'a [u8],
    flags: u16,
    mode: u32,
    oid: [u8; 20],
}

fn entry(label: &[u8]) -> Entry<'_> {
    Entry { label, flags: 0, mode: ORDINARY, oid: EMPTY_BLOB }
}

fn finish(mut data: Vec<u8>) -> Vec<u8> {
    let signature = sha1(&data);
    data.extend_from_slice(&signature);
    data
}

fn fixture(entries: &[Entry<'_>], extras: &[u8]) -> Vec<u8> {
    let mut raw = b"DIRC\0\0\0\x02".to_vec();
    raw.extend_from_slice(&(entries.len() as u32).to_be_bytes());
    for e in entries {
        let start = raw.len();
        let mut stat_cache = [0; 40];
        stat_cache[24..28].copy_from_slice(&e.mode.to_be_bytes());
        raw.extend_from_slice(&stat_cache);
        raw.extend_from_slice(&e.oid);
        raw.extend_from_slice(&(e.flags | e.label.len() as u16).to_be_bytes());
        raw.extend_from_slice(e.label);
        raw.push(0);
        while (raw.len() - start) % 8 != 0 {
            raw.push(0);
        }
    }
    raw.extend_from_slice(extras);
    finish(raw)
}

fn extension(id: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut ext = id.to_vec();
    ext.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    ext.extend_from_slice(payload);
    ext
}

fn recheck_trailer(data: &mut Vec<u8>) {
    data.truncate(data.len() - INDEX_TRAILER);
    let sig = sha1(data);
    data.extend_from_slice(&sig);
}

#[test]
fn stage_zero_is_one_exact_byte_label_and_pins_raw_blob_and_entry_bytes() {
    let doc = fixture(&[entry(b".gitignore"), entry(b"docs/short.md"), entry(b"src/a.rs")], &[]);
    let hit = parse_index_v2(&doc, "docs/short.md").unwrap();
    assert_eq!(hit.label(), "docs/short.md");
    assert_eq!(hit.blob_sha1(), EMPTY_BLOB);
    assert_eq!(hit.full_index_sha256(), sha256(&doc));
    assert_eq!(hit.verify_worktree_before(b"").unwrap(), EMPTY_SHA256);
    assert!(hit.verify_worktree_before(b"\n").is_err());
    assert!(parse_index_v2(&doc, "docs/Short.md").is_err());
    assert!(parse_index_v2(&doc, "docs/not-listed.md").is_err());
    assert!(parse_index_v2(&doc, ".gitignore").is_err());

    let single = fixture(&[entry(b"a.rs")], &[]);
    let original = parse_index_v2(&single, "a.rs").unwrap();
    let mut updated = single.clone();
    updated[INDEX_HEADER + 7] = 1; // one stat-cache byte only
    recheck_trailer(&mut updated);
    let changed = parse_index_v2(&updated, "a.rs").unwrap();
    assert_eq!(original.blob_sha1(), changed.blob_sha1());
    assert_ne!(original.exact_entry_sha256(), changed.exact_entry_sha256());
    assert_ne!(original.full_index_sha256(), changed.full_index_sha256());
}

#[test]
fn reject_untracked_conflicted_nonordinary_unmerged_or_ambiguous_evidence() {
    for flags in [0x1000, 0x2000, 0x3000, 0x4000, 0x8000, 0xc000] {
        let mut e = entry(b"note.txt");
        e.flags = flags;
        assert!(parse_index_v2(&fixture(&[e], &[]), "note.txt").is_err());
    }
    for mode in [0o100755, 0o120000, 0o160000, 0o040000, 0o100664, 0] {
        let mut e = entry(b"note.txt");
        e.mode = mode;
        assert!(parse_index_v2(&fixture(&[e], &[]), "note.txt").is_err());
    }
    let mut zero_oid = entry(b"note.txt");
    zero_oid.oid = [0; 20];
    assert!(parse_index_v2(&fixture(&[zero_oid], &[]), "note.txt").is_err());
    for siblings in [
        [b"A.md".as_slice(), b"a.md".as_slice()],
        [b"dupe.md".as_slice(), b"dupe.md".as_slice()],
        [b"early.md".as_slice(), b"Before.md".as_slice()],
        [b"a".as_slice(), b"a/path.md".as_slice()],
        [b"A/path.md".as_slice(), b"a".as_slice()],
    ] {
        let target = std::str::from_utf8(siblings[0]).unwrap();
        assert!(parse_index_v2(&fixture(&siblings.map(entry), &[]), target).is_err());
    }
    for label in ["../note.txt", "/note.txt", "src//note.txt", "src/./note.txt", "src\\note.txt",
        "COM:note.txt", ".relai/note.txt", "src/.GIT/index", "secrets/note.txt", ".env"] {
        assert!(parse_index_v2(&fixture(&[entry(label.as_bytes())], &[]), label).is_err());
    }
    let bad_hidden = fixture(&[entry(b"bad\0label"), entry(b"note.txt")], &[]);
    assert!(parse_index_v2(&bad_hidden, "note.txt").is_err());
    let few = fixture(&[entry(b"README.md")], &[]);
    assert!(parse_index_v2(&few, "note.txt").is_err());
    assert!(parse_index_v2(&fixture(&[], &[]), "note.txt").is_err());
}

#[test]
fn reject_unrecognized_extension_bad_checksum_bad_padding_and_excess_budget() {
    let only = entry(b"note.txt");
    for id in [b"link", b"sdir", b"REUC", b"EOIE", b"FSMN", b"UNTR", b"ABCD"] {
        assert!(parse_index_v2(&fixture(std::slice::from_ref(&only), &extension(id, b"x")), "note.txt").is_err());
    }
    let good_cache = extension(b"TREE", b"\0-1 0\n");
    let good = fixture(std::slice::from_ref(&only), &good_cache);
    assert!(parse_index_v2(&good, "note.txt").is_ok());
    let repeated = [good_cache.clone(), good_cache].concat();
    assert!(parse_index_v2(&fixture(std::slice::from_ref(&only), &repeated), "note.txt").is_err());
    for broken in [b"\0-1 1\n".as_slice(), b"\0-1 0\nextra", b"\0-1 9999\n", b"\0-1 000\n", b"not-root\0-1 0\n"] {
        assert!(parse_index_v2(&fixture(std::slice::from_ref(&only), &extension(b"TREE", broken)), "note.txt").is_err());
    }
    let raw = fixture(&[only], &[]);
    let mut corrupt = raw.clone();
    corrupt[5] ^= 1;
    assert!(parse_index_v2(&corrupt, "note.txt").is_err());
    let mut wrong_checksum = raw.clone();
    *wrong_checksum.last_mut().unwrap() ^= 1;
    assert!(parse_index_v2(&wrong_checksum, "note.txt").is_err());
    let mut padding = raw.clone();
    padding[INDEX_HEADER + RECORD_HEADER + b"note.txt".len()] = 1;
    recheck_trailer(&mut padding);
    assert!(parse_index_v2(&padding, "note.txt").is_err());
    let mut v3 = raw.clone();
    v3[7] = 3;
    recheck_trailer(&mut v3);
    assert!(parse_index_v2(&v3, "note.txt").is_err());
    let mut excessive = raw.clone();
    excessive[8..12].copy_from_slice(&((MAX_ENTRIES + 1) as u32).to_be_bytes());
    recheck_trailer(&mut excessive);
    assert!(parse_index_v2(&excessive, "note.txt").is_err());
    assert!(parse_index_v2(&vec![0; MAX_INDEX_BYTES + 1], "note.txt").is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn held_descriptor_is_not_the_same_as_a_rebound_index_slot() {
    use std::{fs, io::{Seek as _, SeekFrom}};
    let synthetic = tempfile::tempdir().unwrap();
    let path = synthetic.path().join("inert-index-bytes");
    let moved = synthetic.path().join("inert-previous");
    let bytes = fixture(&[entry(b"note.txt")], &[]);
    fs::write(&path, &bytes).unwrap();
    let mut first = fs::File::open(&path).unwrap();
    first.seek(SeekFrom::Start(7)).unwrap();
    let earlier = read_index_v2(&first, "note.txt").unwrap();
    assert_eq!(first.stream_position().unwrap(), 7);
    assert_eq!(earlier.binding().full_index_sha256(), sha256(&bytes));
    fs::rename(&path, &moved).unwrap();
    fs::write(&path, &bytes).unwrap();
    let current = read_index_v2(&fs::File::open(&path).unwrap(), "note.txt").unwrap();
    assert!(earlier.binding() == current.binding());
    assert!(earlier != current);
    fs::hard_link(&path, synthetic.path().join("inert-extra-link")).unwrap();
    assert!(read_index_v2(&fs::File::open(&path).unwrap(), "note.txt").is_err());
}
