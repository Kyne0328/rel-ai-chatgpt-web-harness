//! Limited default Git SHA-1 abbreviation proof for a tiny managed ODB.
//! No sibling bodies, any clone/fetch, alternates, packs or external programs.
#![cfg(target_os = "linux")]

use crate::owner_review_admission::Unavailable;
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, openat, statat};
use std::collections::BTreeSet;
use std::ffi::CStr;
use std::fs::File;
use std::os::unix::fs::MetadataExt;

const MIN_WIDTH: usize = 7;
const MAX_ENTRIES: usize = 64;
const DIRS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW);
type R<T> = Result<T, Unavailable>;

fn lc_hex(n: &[u8]) -> bool {
    n.iter()
        .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c))
}
fn hex(hash: [u8; 20]) -> String {
    let mut out = String::with_capacity(40);
    const H: &[u8; 16] = b"0123456789abcdef";
    for byte in hash {
        out.push(H[(byte >> 4) as usize] as char);
        out.push(H[(byte & 15) as usize] as char);
    }
    out
}
fn owned(f: &File, want: u64) -> R<()> {
    let m = f.metadata().map_err(|_| Unavailable)?;
    // SAFETY: only queries the local effective user ID.
    let owner = unsafe { libc::geteuid() };
    if m.is_dir() && m.uid() == owner && m.dev() == want && m.mode() & 0o7777 == 0o700 {
        Ok(())
    } else {
        Err(Unavailable)
    }
}
fn open_child(dir: &File, name: &CStr, dev: u64) -> R<File> {
    let f = File::from(openat(dir, name, DIRS, Mode::empty()).map_err(|_| Unavailable)?);
    owned(&f, dev)?;
    Ok(f)
}
fn stream(dir: &File) -> R<Dir> {
    // Open a fresh description at offset zero from the admitted directory.
    Dir::new(openat(dir, c".", DIRS, Mode::empty()).map_err(|_| Unavailable)?)
        .map_err(|_| Unavailable)
}
fn inventory(objects: &File) -> R<BTreeSet<[u8; 40]>> {
    let dev = objects.metadata().map_err(|_| Unavailable)?.dev();
    owned(objects, dev)?;
    let mut dirs = BTreeSet::new();
    let mut names = BTreeSet::new();
    for item in stream(objects)? {
        let item = item.map_err(|_| Unavailable)?;
        let file = item.file_name();
        let slug = file.to_bytes();
        if matches!(slug, b"." | b"..") {
            continue;
        }
        if dirs.len() >= MAX_ENTRIES || !dirs.insert(slug.to_vec()) {
            return Err(Unavailable);
        }
        let child = open_child(objects, file, dev)?;
        if matches!(slug, b"info" | b"pack") {
            for item in stream(&child)? {
                let item = item.map_err(|_| Unavailable)?;
                if !matches!(item.file_name().to_bytes(), b"." | b"..") {
                    return Err(Unavailable);
                }
            }
            continue;
        }
        if slug.len() != 2 || !lc_hex(slug) {
            return Err(Unavailable);
        }
        for leaf in stream(&child)? {
            let leaf = leaf.map_err(|_| Unavailable)?;
            let file = leaf.file_name();
            let tail = file.to_bytes();
            if matches!(tail, b"." | b"..") {
                continue;
            }
            if names.len() >= MAX_ENTRIES || tail.len() != 38 || !lc_hex(tail) {
                return Err(Unavailable);
            }
            let st = statat(&child, file, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| Unavailable)?;
            // SAFETY: only queries the local effective user ID.
            let owner = unsafe { libc::geteuid() };
            if FileType::from_raw_mode(st.st_mode) != FileType::RegularFile
                || st.st_dev != dev
                || st.st_uid != owner
                || st.st_nlink != 1
                || st.st_mode & 0o7033 != 0
            {
                return Err(Unavailable);
            }
            let mut name = [0; 40];
            name[..2].copy_from_slice(slug);
            name[2..].copy_from_slice(tail);
            if !names.insert(name) {
                return Err(Unavailable);
            }
        }
    }
    if !dirs.contains(b"info".as_slice()) || !dirs.contains(b"pack".as_slice()) {
        return Err(Unavailable);
    }
    Ok(names)
}

/// Caller proves no effective unsupported overrides with the same-root
/// managed config allowlist and pins index/root before and after the read.
/// Git v2.56.1 falls back to width seven for a tiny loose-only store.
/// This tranche refuses collisions rather than claiming a larger policy.
/// https://github.com/git/git/blob/v2.56.1/odb.c#L857-L910
pub(crate) fn default_prefixes(
    objects: &File,
    base: [u8; 20],
    current: [u8; 20],
    check_scope: &dyn Fn() -> bool,
) -> R<(String, String)> {
    if !check_scope() {
        return Err(Unavailable);
    }
    let one = inventory(objects)?;
    if one != inventory(objects)? || !check_scope() {
        return Err(Unavailable);
    }
    let from = hex(base);
    let to = hex(current);
    let first = from.as_bytes();
    let last = to.as_bytes();
    let base_key: [u8; 40] = first.try_into().map_err(|_| Unavailable)?;
    if !one.contains(&base_key)
        || one.iter().any(|x| {
            (&x[..MIN_WIDTH] == &first[..MIN_WIDTH] && x.as_slice() != first)
                || (&x[..MIN_WIDTH] == &last[..MIN_WIDTH] && x.as_slice() != last)
        })
    {
        return Err(Unavailable);
    }
    Ok((from[..MIN_WIDTH].to_string(), to[..MIN_WIDTH].to_string()))
}
