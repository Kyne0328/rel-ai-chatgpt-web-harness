//! Pure decoder for one admitted immutable closed one- or two-file snapshot.
//! The caller must pin the repository, its layout/config and recorded HEAD,
//! authorize the literal leaf and History identity, and recheck after reading.
//! No filesystem, process, environment, network, other revision or worktree fallback.
use crate::normal_config::retained_scope::retained_markdown_leaf;
use flate2::{Decompress, FlushDecompress, Status};
use sha1_smol::Sha1;
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Withheld;

pub(crate) struct ExistingBase {
    pub blob: String,
    pub content: String,
    pub sha256: String,
}

pub(crate) struct Proven {
    pub head: String,
    pub parent: String,
    pub path: String,
    pub base: Option<ExistingBase>,
    pub child_blob: String,
    pub content: String,
    pub sha256: String,
    pub additions: u64,
    pub deletions: u64,
}

type R<T> = Result<T, Withheld>;
fn require(condition: bool) -> R<()> {
    if condition { Ok(()) } else { Err(Withheld) }
}
fn oid(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
        && s.bytes().any(|c| c != b'0')
}
fn leaf_ok(leaf: &str) -> bool {
    if retained_markdown_leaf(leaf) {
        return true;
    }
    let Some(stem) = leaf.strip_suffix(".txt") else {
        return false;
    };
    (1..=61).contains(&stem.len())
        && stem.as_bytes()[0].is_ascii_alphanumeric()
        && stem
            .bytes()
            .all(|x| x.is_ascii_alphanumeric() || matches!(x, b'-' | b'_'))
        && !matches!(
            stem.to_ascii_lowercase().as_str(),
            "secret" | "secrets" | "credential" | "credentials"
        )
}
const STORED: usize = 2 * 1024 * 1024 + 4096;
const BLOB: usize = 64 * 1024; // deliberately smaller than the presentation cap.
const LINES: usize = 32;

fn unpack(key: &str, stored: &[u8], kind: &str, body_limit: usize) -> R<Vec<u8>> {
    require(oid(key) && !stored.is_empty() && stored.len() <= STORED)?;
    // At most one bounded zlib member, with its checksum/trailer consumed.
    // total_in distinguishes StreamEnd with trailing data from exact consumption.
    let limit = body_limit + 32;
    let mut stream = Decompress::new(true);
    let mut buf = [0u8; 4096];
    let mut raw = Vec::with_capacity(limit.min(buf.len()));
    loop {
        let (before, old) = (stream.total_in() as usize, stream.total_out() as usize);
        let room = buf.len().min(limit + 1 - raw.len());
        let status = stream
            .decompress(&stored[before..], &mut buf[..room], FlushDecompress::None)
            .map_err(|_| Withheld)?;
        let new = stream.total_out() as usize - old;
        require(raw.len() + new <= limit)?;
        raw.extend_from_slice(&buf[..new]);
        if status == Status::StreamEnd {
            require(stream.total_in() as usize == stored.len())?;
            break;
        }
        require(before != stream.total_in() as usize || new != 0)?;
    }
    let end = raw.iter().position(|&b| b == 0).ok_or(Withheld)?;
    let body_len = raw.len() - end - 1;
    require(body_len <= body_limit && raw[..end] == *format!("{kind} {body_len}").as_bytes())?;
    let mut digest = Sha1::new();
    digest.update(&raw);
    require(digest.digest().to_string() == key)?;
    Ok(raw.split_off(end + 1))
}

struct Objects<'a> {
    read: &'a mut dyn FnMut(&str) -> Option<Vec<u8>>,
    used: BTreeSet<String>,
}
impl Objects<'_> {
    fn get(&mut self, key: &str, kind: &str, cap: usize) -> R<Vec<u8>> {
        require(oid(key) && self.used.insert(key.to_owned()))?;
        unpack(key, &(self.read)(key).ok_or(Withheld)?, kind, cap)
    }
}

fn identity(line: &str, role: &str) -> R<()> {
    let s = line.strip_prefix(role).ok_or(Withheld)?;
    let (name, tail) = s.split_once(" <").ok_or(Withheld)?;
    let (mail, tail) = tail.split_once("> ").ok_or(Withheld)?;
    let (epoch, zone) = tail.split_once(' ').ok_or(Withheld)?;
    require(
        (1..=96).contains(&name.len())
            && name.trim() == name
            && name
                .bytes()
                .all(|c| (32..127).contains(&c) && !matches!(c, b'<' | b'>'))
            && (1..=128).contains(&mail.len())
            && mail
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._+@-".contains(&c))
            && mail
                .split_once('@')
                .is_some_and(|(l, r)| !l.is_empty() && !r.is_empty() && !r.contains('@'))
            && (1..=12).contains(&epoch.len())
            && epoch.bytes().all(|c| c.is_ascii_digit())
            && (epoch == "0" || !epoch.starts_with('0'))
            && zone.len() == 5
            && matches!(zone.as_bytes()[0], b'+' | b'-')
            && zone.as_bytes()[1..].iter().all(u8::is_ascii_digit)
            && &zone[1..3] <= "14"
            && &zone[3..5] < "60"
            && (&zone[1..3] != "14" || &zone[3..5] == "00"),
    )
}

fn commit(body: &[u8], child: bool) -> R<(String, Option<String>)> {
    let text = std::str::from_utf8(body).map_err(|_| Withheld)?;
    let mut lines = text.split('\n');
    let tree = lines
        .next()
        .and_then(|s| s.strip_prefix("tree "))
        .filter(|s| oid(s))
        .ok_or(Withheld)?
        .to_owned();
    let parent = if child {
        Some(
            lines
                .next()
                .and_then(|s| s.strip_prefix("parent "))
                .filter(|s| oid(s))
                .ok_or(Withheld)?
                .into(),
        )
    } else {
        None
    };
    identity(lines.next().ok_or(Withheld)?, "author ")?;
    identity(lines.next().ok_or(Withheld)?, "committer ")?;
    require(lines.next() == Some(""))?;
    let message = lines.next().ok_or(Withheld)?;
    require(
        (1..=512).contains(&message.len())
            && message.bytes().all(|b| (32..127).contains(&b))
            && lines.next() == Some("")
            && lines.next().is_none(),
    )?;
    Ok((tree, parent))
}

// Parse precisely the selected entries in canonical Git byte order. Reject
// other entries outright, without following their identities or names.
fn tree_slots(body: &[u8], leaves: &[&str]) -> R<BTreeMap<String, String>> {
    let mut sorted = leaves.to_vec();
    sorted.sort_unstable();
    let mut rest = body;
    let mut slots = BTreeMap::new();
    for leaf in sorted {
        let marker = format!("100644 {leaf}\0");
        let after_label = rest.strip_prefix(marker.as_bytes()).ok_or(Withheld)?;
        let bytes = after_label.get(..20).ok_or(Withheld)?;
        rest = &after_label[20..];
        let mut hash = String::with_capacity(40);
        for &n in bytes {
            write!(&mut hash, "{n:02x}").map_err(|_| Withheld)?;
        }
        require(oid(&hash) && slots.insert(leaf.to_owned(), hash).is_none())?;
    }
    require(rest.is_empty())?;
    Ok(slots)
}

fn file(o: &mut Objects<'_>, hash: &str) -> R<String> {
    let blob = o.get(hash, "blob", BLOB)?;
    let content = String::from_utf8(blob).map_err(|_| Withheld)?;
    require(
        !content
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')),
    )?;
    Ok(content)
}

// Not a general Git diff algorithm. Prefix/suffix anchors must exhaust the
// exact common-line multiset. Repeated nonblank text is never admitted. For
// the exact README only, repeated unchanged blank separators are allowed
// if each occurrence is paired by order in those fixed anchors on both
// sides. There is no surplus occurrence or alternate maximal alignment.
fn counts(a: &str, b: &str, readme: bool) -> R<(u64, u64)> {
    require(a != b)?;
    let split = |s: &str| s.split_inclusive('\n').take(LINES + 1).count();
    require(split(a) <= LINES && split(b) <= LINES)?;
    let av: Vec<_> = a.split_inclusive('\n').collect();
    let bv: Vec<_> = b.split_inclusive('\n').collect();
    fn frequencies<'a>(lines: &[&'a str]) -> BTreeMap<&'a str, usize> {
        let mut keys = BTreeMap::new();
        for &line in lines {
            *keys.entry(line).or_default() += 1;
        }
        keys
    }
    let akeys = frequencies(&av);
    let bkeys = frequencies(&bv);
    let p = av.iter().zip(&bv).take_while(|(x, y)| x == y).count();
    let s = av[p..]
        .iter()
        .rev()
        .zip(bv[p..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let anchors = av[..p].iter().chain(&av[av.len() - s..]);
    for (keys, other) in [(&akeys, &bkeys), (&bkeys, &akeys)] {
        for (&line, &count) in keys {
            if count > 1 {
                require(
                    readme
                        && matches!(line, "\n" | "\r\n")
                        && other.get(line) == Some(&count)
                        && anchors.clone().filter(|&&seen| seen == line).count() == count,
                )?;
            }
        }
    }
    let shared: usize = akeys
        .iter()
        .map(|(line, &count)| count.min(bkeys.get(line).copied().unwrap_or(0)))
        .sum();
    require(shared == p + s)?;
    Ok(((bv.len() - p - s) as u64, (av.len() - p - s) as u64))
}

/// Reader exposes only sealed pre-enumerated keys and verifies final stability.
pub(crate) fn prove(
    head: &str,
    leaves: &[&str],
    single_added_leaf_candidate: bool,
    mut read: impl FnMut(&str) -> Option<Vec<u8>>,
) -> R<Vec<Proven>> {
    require(
        oid(head)
            && matches!(leaves, [_] | [_, _])
            && (!single_added_leaf_candidate || leaves.len() == 1)
            && leaves.iter().all(|leaf| leaf_ok(leaf))
            && !matches!(leaves, [one, two] if one.eq_ignore_ascii_case(two)),
    )?;
    let mut o = Objects {
        read: &mut read,
        used: BTreeSet::new(),
    };
    let (ct, parent) = commit(&o.get(head, "commit", 2048)?, true)?;
    let parent = parent.ok_or(Withheld)?;
    let (pt, _) = commit(&o.get(&parent, "commit", 2048)?, false)?;
    let tree_cap = 128 * leaves.len();
    let before_tree = o.get(&pt, "tree", tree_cap)?;
    let before = if single_added_leaf_candidate {
        // Parent absence is a positive authenticated empty-tree proof, not a
        // relaxed object lookup, missing blob, or current worktree observation.
        require(before_tree.is_empty())?;
        None
    } else {
        Some(tree_slots(&before_tree, leaves)?)
    };
    let after = tree_slots(&o.get(&ct, "tree", tree_cap)?, leaves)?;
    let hash = |s: &str| format!("{:x}", Sha256::digest(s.as_bytes()));
    let mut proved = Vec::with_capacity(leaves.len());
    for &leaf in leaves {
        let child_blob = after.get(leaf).ok_or(Withheld)?;
        let base = before.as_ref().map(|slots| {
            let blob = slots.get(leaf).ok_or(Withheld)?.to_owned();
            let content = file(&mut o, &blob)?;
            Ok(ExistingBase { blob, sha256: hash(&content), content })
        }).transpose()?;
        let content = file(&mut o, child_blob)?;
        let (additions, deletions) = if let Some(base) = base.as_ref() {
            counts(&base.content, &content, retained_markdown_leaf(leaf))?
        } else {
            // No common-line alignment is possible with a proved absent base.
            // Repeated lines and final missing LF are literal additions.
            let added = content.split_inclusive('\n').take(LINES + 1).count();
            require((1..=LINES).contains(&added))?;
            (added as u64, 0)
        };
        proved.push(Proven {
            head: head.to_owned(),
            parent: parent.clone(),
            path: leaf.to_owned(),
            base,
            child_blob: child_blob.clone(),
            sha256: hash(&content),
            content,
            additions,
            deletions,
        });
    }
    let exact_object_count = if single_added_leaf_candidate { 5 } else { 4 + 2 * leaves.len() };
    require(o.used.len() == exact_object_count)?;
    Ok(proved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_baseline_keeps_text_unique_and_markdown_allows_only_exact_readme() {
        assert!(leaf_ok("README.md"));
        assert!(leaf_ok("owned-note.txt"));
        for p in [
            "readme.md",
            "docs/README.md",
            "AGENTS.md",
            "../README.md",
            ".README.md",
            "note.html",
            "secrets.txt",
        ] {
            assert!(!leaf_ok(p), "{p}");
        }
        let before =
            "# Review note\r\n\r\nOriginal retained line.\r\n\r\nOriginal trailing spaces  \r\n";
        let after =
            "# Review note\r\n\r\nRevised retained line.\r\n\r\nOriginal trailing spaces  \r\n";
        assert_eq!(counts(before, after, true), Ok((1, 1)));
        assert_eq!(counts(before, after, false), Err(Withheld));
        assert_eq!(
            counts("left\nold\nright\n", "left\nnew\nright\n", false),
            Ok((1, 1))
        );
    }

    #[test]
    fn shared_reorder_or_repeat_ambiguity_fails_closed() {
        for (before, after) in [
            ("a\n\nold\n\nz\n", "a\n\nnew\nz\n"),
            ("a\n\nold\n\nz\n", "a\n\nnew\n\n\nz\n"),
            ("a\n\nold\n\nz\n", "a\nnew\n\n\nz\n"),
            ("a\nagain\nold\nagain\nz\n", "a\nagain\nnew\nagain\nz\n"),
            ("a\nfirst\nsecond\nz\n", "a\nsecond\nfirst\nz\n"),
        ] {
            assert_eq!(counts(before, after, true), Err(Withheld));
        }
    }
}
