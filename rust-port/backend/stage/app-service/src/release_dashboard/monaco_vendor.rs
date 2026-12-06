//! Read-only, optional Linux mount for the released Monaco AMD distribution.
use rustix::fs::{Dir, Mode, OFlags, open, openat};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{File, Metadata},
    io::{self, Read},
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::{Component, Path},
};

include!("monaco_pins.rs");

const MAX_ASSET: usize = 7_034_765;
const JS: &str = "application/javascript; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid Monaco asset inventory")
}

// Exclude atime: this provider's own reads may change it.
#[derive(Debug, Eq, PartialEq)]
struct Stamp(u64, u64, u32, u32, u32, u64, u64, i64, i64, i64, i64);
fn stamp(m: &Metadata) -> Stamp {
    Stamp(
        m.dev(),
        m.ino(),
        m.mode(),
        m.uid(),
        m.gid(),
        m.nlink(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    )
}

fn trusted(m: &Metadata) -> bool {
    (m.uid() == 0 || m.uid() == rustix::process::geteuid().as_raw()) && m.mode() & 0o022 == 0
}

fn dflags() -> OFlags {
    OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}

// Never resolve an untrusted leaf, unknown entry or intermediate symlink.
fn dir_at(d: &File, name: &std::ffi::OsStr) -> io::Result<File> {
    Ok(File::from(openat(d, name, dflags(), Mode::empty())?))
}
fn leaf_at(d: &File, name: &str) -> io::Result<File> {
    Ok(File::from(openat(
        d,
        name,
        OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?))
}
fn open_parent(public: &Path) -> io::Result<File> {
    let parent = public
        .parent()
        .filter(|p| p.is_absolute())
        .ok_or_else(invalid)?;
    let mut dir = File::from(open("/", dflags(), Mode::empty())?);
    for component in parent.components() {
        match component {
            Component::RootDir => (),
            Component::Normal(name) => dir = dir_at(&dir, name)?,
            _ => return Err(invalid()),
        }
    }
    Ok(dir)
}

struct SealedDir {
    fd: File,
    mark: Stamp,
}

pub struct Monaco {
    dirs: BTreeMap<&'static str, SealedDir>,
    leaves: BTreeMap<&'static str, Stamp>,
}

fn split(literal: &str) -> (&str, &str) {
    literal.rsplit_once('/').unwrap_or(("", literal))
}
impl Monaco {
    /// Discover ONLY the fixed sibling of the selected public directory.
    pub fn open(public: &Path) -> io::Result<Option<Self>> {
        let parent = open_parent(public)?;
        let opt = |r: io::Result<File>| match r {
            Ok(file) => Ok(Some(file)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        };
        let Some(vendor) = opt(dir_at(&parent, "vendor".as_ref()))? else {
            return Ok(None);
        };
        let Some(monaco) = opt(dir_at(&vendor, "monaco".as_ref()))? else {
            return Ok(None);
        };
        if !trusted(&parent.metadata()?) || !trusted(&vendor.metadata()?) {
            return Err(invalid());
        }
        // The public document root itself must not alias a different layout.
        dir_at(&parent, public.file_name().ok_or_else(invalid)?)?;
        let mut mount = Self {
            dirs: BTreeMap::new(),
            leaves: BTreeMap::new(),
        };
        mount.inventory("", monaco)?;
        if mount.leaves.len() != PINS.len() {
            return Err(invalid());
        }
        mount.check_dirs()?;
        Ok(Some(mount))
    }

    /// Derive direct children only from the compiled manifest. No names from the
    /// filesystem flow into openat, and unknown entries are never even stat'ed.
    fn inventory(&mut self, rel: &'static str, fd: File) -> io::Result<()> {
        let meta = fd.metadata()?;
        if !meta.is_dir() || !trusted(&meta) {
            return Err(invalid());
        }
        let mark = stamp(&meta);
        let mut allowed = BTreeMap::new();
        for &(path, size, _) in PINS {
            let suffix = if rel.is_empty() {
                path
            } else {
                let Some(t) = path.strip_prefix(rel).and_then(|r| r.strip_prefix('/')) else {
                    continue;
                };
                t
            };
            let child = suffix.split('/').next().ok_or_else(invalid)?;
            let is_dir = child.len() != suffix.len();
            let full = &path[..path.len() - suffix.len() + child.len()];
            allowed.insert(child, (full, is_dir, size));
        }
        let rd = openat(
            &fd,
            ".",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        let mut seen = BTreeSet::new();
        for entry in Dir::new(rd)? {
            let entry = entry?;
            let name = entry.file_name().to_str().map_err(|_| invalid())?;
            if name == "." || name == ".." {
                continue;
            }
            let (&name, &(full, is_dir, len)) = allowed.get_key_value(name).ok_or_else(invalid)?;
            if !seen.insert(name) {
                return Err(invalid());
            }
            if is_dir {
                self.inventory(full, dir_at(&fd, name.as_ref())?)?;
            } else {
                let m = leaf_at(&fd, name)?.metadata()?;
                if !m.is_file() || !trusted(&m) || m.len() != len as u64 || len > MAX_ASSET {
                    return Err(invalid());
                }
                self.leaves.insert(full, stamp(&m));
            }
        }
        if seen.len() != allowed.len() || stamp(&fd.metadata()?) != mark {
            return Err(invalid());
        }
        self.dirs.insert(rel, SealedDir { fd, mark });
        Ok(())
    }

    fn check_dirs(&self) -> io::Result<()> {
        for dir in self.dirs.values() {
            if stamp(&dir.fd.metadata()?) != dir.mark {
                return Err(invalid());
            }
        }
        Ok(())
    }

    /// Accepts only the literal, undecoded suffix following /vendor/monaco/.
    pub fn get(&self, literal: &str) -> io::Result<Option<(Vec<u8>, &'static str)>> {
        let Ok(idx) = PINS.binary_search_by_key(&literal, |p| p.0) else {
            return Ok(None);
        };
        let (path, size, digest) = PINS[idx];
        let mark = self.leaves.get(path).ok_or_else(invalid)?;
        self.check_dirs()?;
        let (parent, leaf) = split(path);
        let d = self.dirs.get(parent).ok_or_else(invalid)?;
        let pin = leaf_at(&d.fd, leaf)?;
        let m = pin.metadata()?;
        if !m.is_file()
            || !trusted(&m)
            || m.len() != size as u64
            || size > MAX_ASSET
            || stamp(&m) != *mark
        {
            return Err(invalid());
        }
        // The ONLY followed link is the kernel's magic link to our live O_PATH
        // descriptor, after verifying its regular type. No second path lookup
        // by name can switch the body to a FIFO, device or outside file.
        let mut reader = File::open(format!("/proc/self/fd/{}", pin.as_raw_fd()))?;
        if stamp(&reader.metadata()?) != *mark {
            return Err(invalid());
        }
        let mut data = vec![0; size];
        reader.read_exact(&mut data)?;
        if reader.read(&mut [0u8; 1])? != 0
            || stamp(&reader.metadata()?) != *mark
            || format!("{:x}", Sha256::digest(&data)) != digest
        {
            return Err(invalid());
        }
        self.check_dirs()?;
        Ok(Some((data, if path.ends_with(".css") { CSS } else { JS })))
    }
}
