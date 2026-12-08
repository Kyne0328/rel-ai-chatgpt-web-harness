//! Installed named project-skill lookup. The host pins the actual .agents/skills
//! directory under the authenticated primary workspace. This reader never opens
//! a request-derived path, runs a skill, or searches other catalogs.
use crate::{
    linux,
    project_skill::{BOUNDARY, canonical_name, trim_tagged_description as trim_js},
};
use icu_collator::{Collator, options::CollatorOptions};
use icu_locale_core::locale;
use rustix::fs::{Dir, FileType, Mode, OFlags, ResolveFlags, fcntl_getfl, openat2};
use serde_json::{Value, json};
use std::{
    fs::{File, Metadata},
    io,
    os::{
        fd::AsRawFd,
        unix::fs::{FileExt, MetadataExt},
    },
};

const DENIED: &str = "Project skill unavailable.";
const MAX_MANIFEST: usize = 512 * 1024;
const MAX_SCAN: usize = 2 * 1024 * 1024;
const MAX_ENTRIES: usize = 64;

#[derive(PartialEq, Eq)]
struct Stamp(u64, u64, u32, u64, u64, i64, i64, i64, i64);
fn stamp(m: &Metadata) -> Stamp {
    Stamp(
        m.dev(),
        m.ino(),
        m.mode(),
        m.nlink(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    )
}
fn observe(f: &File) -> Result<Stamp, &'static str> {
    Ok(stamp(&f.metadata().map_err(|_| DENIED)?))
}

// O_PATH + O_NOFOLLOW identifies a symlink without following it. A missing,
// oversized or non-file manifest is ineligible in the released discovery.
fn manifest(dir: &File) -> Result<Option<File>, &'static str> {
    match openat2(
        dir,
        "SKILL.md",
        OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_XDEV | ResolveFlags::NO_SYMLINKS,
    ) {
        Ok(fd) => Ok(Some(fd.into())),
        Err(rustix::io::Errno::NOENT) => Ok(None),
        Err(_) => Err(DENIED),
    }
}

struct Seen {
    folder: String,
    dir: File,
    directory: Stamp,
    manifest: Option<(File, Stamp)>,
}
impl Seen {
    fn new(root: &File, folder: String) -> Result<Self, &'static str> {
        let dir = linux::open_directory(root, &folder).map_err(|_| DENIED)?;
        let directory = observe(&dir)?;
        let manifest = manifest(&dir)?
            .map(|pin| observe(&pin).map(|s| (pin, s)))
            .transpose()?;
        Ok(Self {
            folder,
            dir,
            directory,
            manifest,
        })
    }
    fn validate(&self, root: &File) -> Result<(), &'static str> {
        let again = linux::open_directory(root, &self.folder).map_err(|_| DENIED)?;
        if observe(&again)? != self.directory || observe(&self.dir)? != self.directory {
            return Err(DENIED);
        }
        match (&self.manifest, manifest(&again)?) {
            (None, None) => Ok(()),
            (Some((pin, first)), Some(now))
                if *first == observe(pin)? && *first == observe(&now)? =>
            {
                Ok(())
            }
            _ => Err(DENIED),
        }
    }
}

// Last occurrence wins. This is the release's deliberately small line parser,
// not a YAML interpreter. A malformed/missing fence means no frontmatter.
fn metadata_fields(text: &str) -> (Option<&str>, Option<&str>) {
    let mut name = None;
    let mut description = None;
    let Some((header, _)) = text.strip_prefix("---").and_then(|v| v.split_once("\n---")) else {
        return (None, None);
    };
    for line in header.split('\n') {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = trim_js(key);
        let value = trim_js(value);
        if value.contains(['\r', '\u{2028}', '\u{2029}']) {
            continue;
        }
        if key.eq_ignore_ascii_case("name") {
            name = Some(value);
        }
        if key.eq_ignore_ascii_case("description") {
            description = Some(value);
        }
    }
    (name, description)
}
fn unquote(v: &str) -> Option<String> {
    let v = trim_js(v);
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        return match serde_json::from_str::<String>(v) {
            Ok(s) => Some(trim_js(&s).into()),
            // JS JSON strings can contain a lone surrogate; Rust strings cannot.
            // Never substitute a different description or winner for that case.
            Err(_)
                if v.as_bytes().windows(6).any(|w| {
                    w.starts_with(b"\\u")
                        && std::str::from_utf8(&w[2..])
                            .ok()
                            .and_then(|s| u16::from_str_radix(s, 16).ok())
                            .is_some_and(|n| (0xd800..=0xdfff).contains(&n))
                }) =>
            {
                None
            }
            Err(_) => Some(trim_js(&v[1..v.len() - 1]).into()),
        };
    }
    if v.len() >= 2 && v.starts_with('\'') && v.ends_with('\'') {
        return Some(trim_js(&v[1..v.len() - 1]).into());
    }
    Some(v.into())
}

/// Some: exact project winner. None: no project winner, or a stable shape
/// outside this bounded native implementation; the caller may resume its full
/// authorized lookup. Any I/O/race/custody failure is Err, never None.
pub fn call_installed_project_skill(
    root: &File,
    workspace: &str,
    requested: &str,
    max_bytes: usize,
) -> Result<Option<Value>, &'static str> {
    if !canonical_name(requested) || workspace.is_empty() || workspace.len()>1000 ||
        matches!(workspace,"."|"..") || workspace.contains(['/', '\\', ':']) ||
        workspace.chars().any(|c|c.is_control() || matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')) ||
        !(1000..=MAX_MANIFEST).contains(&max_bytes) {return Err(DENIED);}
    let flags = fcntl_getfl(root).map_err(|_| DENIED)?;
    let m = root.metadata().map_err(|_| DENIED)?;
    if flags & OFlags::RWMODE != OFlags::RDONLY
        || flags.contains(OFlags::PATH)
        || !m.is_dir()
        || m.nlink() == 0
    {
        return Err(DENIED);
    }
    let first = stamp(&m);
    let mut seen = Vec::new();
    let result = lookup(root, workspace, requested, max_bytes, &mut seen)?;
    // Recheck the entire prefix through the first winner; a changed earlier
    // manifest can change which skill wins even when the winner did not change.
    for candidate in &seen {
        candidate.validate(root)?;
    }
    if observe(root)? != first {
        return Err(DENIED);
    }
    Ok(result)
}

fn lookup(
    root: &File,
    workspace: &str,
    requested: &str,
    max_bytes: usize,
    seen: &mut Vec<Seen>,
) -> Result<Option<Value>, &'static str> {
    let dir = linux::open_directory(root, ".").map_err(|_| DENIED)?;
    let mut folders = Vec::new();
    let mut count = 0;
    for entry in Dir::read_from(&dir).map_err(|_| DENIED)? {
        let entry = entry.map_err(|_| DENIED)?;
        let name = entry.file_name().to_bytes();
        if name == b"." || name == b".." {
            continue;
        }
        count += 1;
        if count > MAX_ENTRIES {
            return Ok(None);
        }
        if entry.file_type() == FileType::Unknown {
            return Err(DENIED);
        }
        if entry.file_type() != FileType::Directory {
            continue;
        }
        if name.is_empty()
            || name.len() > 128
            || !name[0].is_ascii_alphanumeric()
            || !name
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(b))
        {
            return Ok(None);
        }
        let folder = std::str::from_utf8(name).map_err(|_| DENIED)?;
        // The installed native slice never probes credential-shaped or private
        // file selectors. A protected candidate is not authority to open it.
        if !crate::ordinary_navigation_label(folder) {
            return Ok(None);
        }
        folders.push(folder.to_owned());
    }
    let collator = Collator::try_new(locale!("en-US").into(), CollatorOptions::default())
        .map_err(|_| DENIED)?;
    folders.sort_by(|a, b| collator.compare(a, b).then_with(|| a.cmp(b)));
    let mut remaining = MAX_SCAN;
    for folder in folders {
        seen.push(Seen::new(root, folder)?);
        let candidate = seen.last().ok_or(DENIED)?;
        let Some((pin, original)) = &candidate.manifest else {
            continue;
        };
        let m = pin.metadata().map_err(|_| DENIED)?;
        if stamp(&m) != *original {
            return Err(DENIED);
        }
        if !m.is_file() || m.len() > MAX_MANIFEST as u64 {
            continue;
        }
        if m.nlink() != 1 {
            return Err(DENIED);
        }
        let len = m.len() as usize;
        if len > remaining {
            return Ok(None);
        }
        remaining -= len;
        // Reopen only our OWN pinned O_PATH regular-file handle for reading,
        // never a request string or an unverified replacement device/FIFO.
        let reader =
            File::open(format!("/proc/self/fd/{}", pin.as_raw_fd())).map_err(|_| DENIED)?;
        if observe(&reader)? != *original {
            return Err(DENIED);
        }
        let mut bytes = vec![0; len];
        reader.read_exact_at(&mut bytes, 0).map_err(|_| DENIED)?;
        loop {
            match reader.read_at(&mut [0u8; 1], len as u64) {
                Ok(0) => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                _ => return Err(DENIED),
            }
        }
        if observe(&reader)? != *original {
            return Err(DENIED);
        }
        let text = String::from_utf8_lossy(&bytes);
        let (name, desc) = metadata_fields(&text);
        let Some(authored) = unquote(name.unwrap_or("")) else {
            return Ok(None);
        };
        let name = if authored.is_empty() {
            candidate.folder.to_lowercase()
        } else {
            authored.to_lowercase()
        };
        if name != requested {
            continue;
        }
        let Some(description) = unquote(desc.unwrap_or("")) else {
            return Ok(None);
        };
        let Some(description) =
            String::from_utf16(&description.encode_utf16().take(500).collect::<Vec<_>>()).ok()
        else {
            return Ok(None);
        };
        let n = bytes.len().min(max_bytes);
        let truncated = n < bytes.len();
        let item = json!({"type":"skill","name":name,"description":description,"source":"project",
            "path":format!(".agents/skills/{}/SKILL.md",candidate.folder),"content":String::from_utf8_lossy(&bytes[..n]),
            "bytes":bytes.len(),"truncated":truncated,"securityBoundary":BOUNDARY});
        let mut result = json!({"ok":true,"workspace":workspace,"items":[item],"skipped":[],"requestedCount":1,"returnedCount":1});
        if truncated {
            result["truncated"] = json!(true);
        }
        return Ok(Some(result));
    }
    Ok(None)
}
