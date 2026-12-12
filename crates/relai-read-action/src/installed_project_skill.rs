//! Installed named project-skill lookup. The host pins the actual .agents/skills
//! directory under the authenticated primary workspace. This reader never opens
//! a request-derived path, runs a skill, or searches other catalogs.
use crate::{
    MAX_INSTALLED_NAMED_SKILL_BYTES, MAX_INSTALLED_NAMED_SKILL_JSON_BYTES, linux,
    project_skill::{BOUNDARY, canonical_name, trim_tagged_description as trim_js},
};
use icu_collator::{Collator, options::CollatorOptions};
use icu_locale_core::locale;
use rustix::fs::{Dir, FileType, Mode, OFlags, ResolveFlags, fcntl_getfl, openat2};
use serde_json::{Map, Value, json};
use std::{
    fs::{self, File, Metadata},
    io,
    os::{
        fd::AsRawFd,
        unix::fs::{FileExt, MetadataExt},
    },
    path::Path,
};

const DENIED: &str = "Project skill unavailable.";
const DISCOVERY_INCOMPLETE: &str = "SKILL_DISCOVERY_INCOMPLETE";
const MAX_MANIFEST: usize = MAX_INSTALLED_NAMED_SKILL_BYTES;
const MAX_SCAN: usize = 2 * 1024 * 1024;
const MAX_ENTRIES: usize = 64;
const MAX_REQUESTED_BYTES: usize = 10 * 1024 * 1024;

/// The two process-owned local catalogs used by the released discovery order.
/// The request can name a skill, but it cannot select one of these roots.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocalCatalog {
    Project,
    User,
}

/// Validate the public named-skill shape before Work admission or any catalog
/// is observed.  Roots and manifests remain server-owned; only the selected
/// name and bounded display options cross this boundary.
pub fn validate_installed_skill_arguments(
    args: &Map<String, Value>,
    workspace: Option<&str>,
    direct: bool,
) -> Result<(), &'static str> {
    if args.keys().any(|key| {
        !matches!(
            key.as_str(),
            "workspace" | "skill" | "maxBytes" | "guidanceMode" | "asResource" | "root"
        )
    }) {
        return Err("INVALID_TOOL_ARGUMENTS");
    }
    if direct {
        if args
            .get("workspace")
            .and_then(Value::as_str)
            .is_some_and(|value| value != crate::DIRECT_ALIAS)
        {
            return Err("DIRECT_FILESYSTEM_SCOPE_CONFLICT");
        }
    } else if args.contains_key("root") {
        return Err("DIRECT_FILESYSTEM_SCOPE_CONFLICT");
    }
    if let Some(alias) = workspace {
        if args.get("workspace").and_then(Value::as_str) != Some(alias) {
            return Err("WORKSPACE_ALIAS_INVALID");
        }
    } else if !direct && args.get("workspace").and_then(Value::as_str).is_none() {
        return Err("WORKSPACE_ALIAS_INVALID");
    }
    let Some(requested) = args.get("skill").and_then(Value::as_str) else {
        return Err("INVALID_TOOL_ARGUMENTS");
    };
    if !canonical_name(requested) {
        return Err("INVALID_TOOL_ARGUMENTS");
    }
    if let Some(max_bytes) = args.get("maxBytes") {
        let valid = max_bytes
            .as_f64()
            .is_some_and(|value| value.is_finite()
                && value.fract() == 0.0
                && (1_000.0..=MAX_REQUESTED_BYTES as f64).contains(&value));
        if !valid {
            return Err("INVALID_TOOL_ARGUMENTS");
        }
    }
    if args
        .get("guidanceMode")
        .is_some_and(|value| !matches!(value.as_str(), Some("full" | "compact" | "none")))
        || args
            .get("asResource")
            .is_some_and(|value| value != &Value::Bool(false))
    {
        return Err("INVALID_TOOL_ARGUMENTS");
    }
    Ok(())
}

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

/// Snapshot has two stock display bounds in UTF-16 code units. When one
/// cuts a surrogate pair, keep the high unit separate on the private JSON
/// channel; Rust strings cannot carry it, while the JavaScript transport can.
pub fn snapshot_prefix_wire(units: &[u16]) -> Value {
    if let Some((&last, prefix)) = units.split_last()
        && (0xd800..=0xdbff).contains(&last)
    {
        json!({"prefix":String::from_utf16_lossy(prefix),"lastHighSurrogate":last})
    } else {
        Value::String(String::from_utf16_lossy(units))
    }
}

/// Snapshot and named Read use the same front matter and alias rules.
/// An explicit invalid alias never falls back to the directory name.
pub fn snapshot_skill_fields(folder: &str, bytes: &[u8]) -> Option<(String, Value)> {
    let text = String::from_utf8_lossy(bytes);
    let (name, description) = metadata_fields(&text);
    let authored = unquote(name.unwrap_or(""))?;
    let name = if authored.is_empty() { trim_js(folder) } else { &authored }.to_lowercase();
    if !canonical_name(&name) {
        return None;
    }
    let description = unquote(description.unwrap_or(""))?;
    let units = description.encode_utf16().take(500).collect::<Vec<_>>();
    Some((name, snapshot_prefix_wire(&units)))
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
    Ok(match find_installed_project_skill(root, workspace, requested, max_bytes)? {
        FindResult::Proven(result) => Some(result),
        FindResult::CompleteMiss | FindResult::Incomplete => None,
    })
}

// A native named lookup owns the whole catalog order. Unlike the old
// optional project helper, it cannot treat an unfinished scan as absence.
enum FindResult {
    Proven(Value),
    CompleteMiss,
    Incomplete,
}

fn find_installed_project_skill(
    root: &File,
    workspace: &str,
    requested: &str,
    max_bytes: usize,
) -> Result<FindResult, &'static str> {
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
) -> Result<FindResult, &'static str> {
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
            return Ok(FindResult::Incomplete);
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
            return Ok(FindResult::Incomplete);
        }
        let folder = std::str::from_utf8(name).map_err(|_| DENIED)?;
        // The installed native slice never probes credential-shaped or private
        // file selectors. A protected candidate is not authority to open it.
        if !crate::ordinary_navigation_label(folder) {
            return Ok(FindResult::Incomplete);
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
            return Ok(FindResult::Incomplete);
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
            return Ok(FindResult::Incomplete);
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
            return Ok(FindResult::Incomplete);
        };
        let Some(description) =
            String::from_utf16(&description.encode_utf16().take(500).collect::<Vec<_>>()).ok()
        else {
            return Ok(FindResult::Incomplete);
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
        return Ok(FindResult::Proven(result));
    }
    Ok(FindResult::CompleteMiss)
}

/// Look up a process-owned local catalog through a path that was admitted by
/// the native owner. Missing catalogs are an ordinary miss; incomplete,
/// symlinked, retargeted, or unreadable catalogs do not fall through to a
/// lower-precedence catalog.
pub fn call_installed_local_skill_at(
    root: &Path,
    workspace: &str,
    requested: &str,
    max_bytes: usize,
    catalog: LocalCatalog,
) -> Result<Option<Value>, &'static str> {
    if !root.is_absolute() {
        return Err(DENIED);
    }
    let stat = match fs::symlink_metadata(root) {
        Ok(stat) => stat,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(DENIED),
    };
    if !stat.is_dir() || stat.file_type().is_symlink() {
        return Err(DENIED);
    }
    let canonical = fs::canonicalize(root).map_err(|_| DENIED)?;
    if canonical != root {
        return Err(DENIED);
    }
    let file = File::open(root).map_err(|_| DENIED)?;
    let before = observe(&file)?;
    // Explicit public maxBytes may be larger, but a named skill uses the
    // same raw selection limit as its existing local manifest observation.
    let result = find_installed_project_skill(
        &file,
        workspace,
        requested,
        max_bytes.min(MAX_MANIFEST),
    )?;
    if observe(&file)? != before || fs::canonicalize(root).map_err(|_| DENIED)? != canonical {
        return Err(DENIED);
    }
    let mut body = match result {
        FindResult::Proven(body) => body,
        FindResult::Incomplete => return Err(DISCOVERY_INCOMPLETE),
        FindResult::CompleteMiss => {
            // Preserve the existing denial for a matching exact-name entry
            // whose shape was not eligible for stable local observation.
            if requested_local_candidate(root, requested)? {
                return Err(DENIED);
            }
            return Ok(None);
        }
    };
    if catalog == LocalCatalog::User {
        let Some(item) = body["items"].as_array_mut().and_then(|items| items.first_mut()) else {
            return Err(DENIED);
        };
        let Some(name) = item["name"].as_str().map(str::to_owned) else {
            return Err(DENIED);
        };
        item["source"] = Value::String("user".into());
        item["path"] = Value::String(format!("user:{name}"));
    }
    Ok(Some(body))
}

fn extension_identifier(value: &str) -> bool {
    (1..=80).contains(&value.len())
        && value
            .as_bytes()
            .first()
            .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'-'))
}

fn requested_local_candidate(root: &Path, requested: &str) -> Result<bool, &'static str> {
    let entries = fs::read_dir(root).map_err(|_| DENIED)?;
    for entry in entries {
        let entry = entry.map_err(|_| DENIED)?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.eq_ignore_ascii_case(requested) {
            continue;
        }
        let stat = fs::symlink_metadata(entry.path()).map_err(|_| DENIED)?;
        if stat.file_type().is_symlink() || !stat.is_dir() {
            return Err(DENIED);
        }
        let skill = entry.path().join("SKILL.md");
        match fs::symlink_metadata(skill) {
            Ok(stat) if stat.file_type().is_symlink() || !stat.is_file() => return Err(DENIED),
            Ok(_) => return Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(_) => return Err(DENIED),
        }
    }
    Ok(false)
}

fn local_envelope(body: Value) -> Result<Value, &'static str> {
    let workspace = body["workspace"].as_str().ok_or(DENIED)?;
    let item = body["items"]
        .as_array()
        .and_then(|items| items.first())
        .ok_or(DENIED)?;
    let path = item["path"].as_str().ok_or(DENIED)?;
    let content = item["content"].as_str().ok_or(DENIED)?;
    let mut text = format!("Rel.AI operation succeeded.\nWorkspace: {workspace}");
    if !content.is_empty() {
        let mut units = 0;
        let cut = content.char_indices().find_map(|(offset, character)| {
            units += character.len_utf16();
            (units > 1_200).then_some(offset)
        });
        text.push_str(&format!("\nRead {path}: {}", &content[..cut.unwrap_or(content.len())]));
    }
    let result = json!({
        "content": [{"type": "text", "text": text}],
        "structuredContent": body,
        "isError": false,
    });
    if serde_json::to_vec(&result)
        .map_or(true, |encoded| encoded.len() > MAX_INSTALLED_NAMED_SKILL_JSON_BYTES)
    {
        return Err(DENIED);
    }
    Ok(result)
}

/// The stock precedence is project, verified extension, then approved user
/// catalog. Every tier receives a server-selected root; the request never
/// supplies a path, manifest, HOME, or extension record.
pub fn call_installed_named_skill(
    project_root: &Path,
    extension_root: &Path,
    user_root: &Path,
    application_version: &str,
    workspace: &str,
    requested: &str,
    max_bytes: usize,
) -> Result<Option<Value>, &'static str> {
    if !canonical_name(requested) {
        return Err(DENIED);
    }
    let project = call_installed_local_skill_at(
        project_root,
        workspace,
        requested,
        max_bytes,
        LocalCatalog::Project,
    )?;
    if let Some(body) = project {
        return local_envelope(body).map(Some);
    }

    // Extension identifiers are intentionally narrower than local skill names.
    // An underscore (or other local-only character) skips this tier and may
    // still match the approved user catalog, rather than being rejected by the
    // extension authority as an invalid package identifier.
    if extension_identifier(requested) {
        let policy = crate::InstalledExtensionPolicy::for_current_process(
            extension_root.to_owned(),
            application_version,
        );
        match crate::call_installed_extension_skill(
            &policy,
            workspace,
            requested,
            max_bytes,
        )
        .map_err(|_| DENIED)?
        {
            Some(result) => return Ok(Some(result)),
            None => (),
        }
    }

    let user = call_installed_local_skill_at(
        user_root,
        workspace,
        requested,
        max_bytes,
        LocalCatalog::User,
    )?;
    if let Some(body) = user {
        return local_envelope(body).map(Some);
    }
    let error = format!("Unknown discovered skill: {requested}");
    Ok(Some(json!({
        "content": [{"type":"text","text":error}],
        "structuredContent": {"ok":false,"error":error},
        "isError": true
    })))
}
