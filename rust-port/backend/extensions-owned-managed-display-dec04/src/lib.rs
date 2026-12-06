//! Detached Linux-only, read-only inventory. No configuration/path discovery or runtime probes.
//! Only a trusted host can bind an already opened state directory and hold the owner.
#![forbid(unsafe_code)]
#![cfg(target_os = "linux")]
use rustix::fd::{AsFd, OwnedFd};
use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags as O, ResolveFlags as R, Stat};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::Read;
use std::sync::{Arc, RwLock};
mod managed;

#[derive(Clone)]
pub struct Ticket(Arc<()>);
#[derive(Default)]
pub struct Owner(RwLock<Option<Binding>>);
struct Binding {
    ticket: Ticket,
    root: OwnedFd,
    seal: Stat,
}

impl Owner {
    /// Bind only a state descriptor already authorized by the host config owner.
    /// Failure retires the previous generation too. Tokens are local and unforgeable.
    pub fn bind(&self, root: OwnedFd) -> Option<Ticket> {
        let mut guard = self.0.write().ok()?;
        *guard = None;
        let st = fs::fstat(&root).ok()?;
        if !dir(&st, st.st_dev) {
            return None;
        }
        let ticket = Ticket(Arc::new(()));
        *guard = Some(Binding {
            ticket: ticket.clone(),
            root,
            seal: st,
        });
        Some(ticket)
    }
    pub fn retire(&self) {
        if let Ok(mut guard) = self.0.write() {
            *guard = None;
        }
    }
    pub fn inventory(&self, ticket: &Ticket) -> OwnedInventory {
        let Ok(owner) = self.0.read() else {
            return OwnedInventory::Unavailable;
        };
        let Some(binding) = owner.as_ref() else {
            return OwnedInventory::Unavailable;
        };
        if !Arc::ptr_eq(&binding.ticket.0, &ticket.0) {
            return OwnedInventory::Unavailable;
        }
        read_inventory(&binding.root, &binding.seal).unwrap_or(OwnedInventory::Unavailable)
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum OwnedInventory {
    Unavailable,
    Known {
        index: Index,
        rows: Vec<InstalledRow>,
    },
}
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Index {
    Absent,
    Present,
}
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum InstalledRow {
    Verified {
        id: String,
        name: String,
        description: String,
        version: String,
        kind: Kind,
        publisher: String,
        permissions: Vec<String>,
        readiness: Readiness,
        provenance: Provenance,
    },
    Invalid {
        id: String,
    },
    Unverified {
        id: String,
    },
}
impl InstalledRow {
    fn sort_fields(&self) -> (&str, &str) {
        match self {
            Self::Verified { name, id, .. } => (name, id),
            Self::Invalid { id } | Self::Unverified { id } => (id, id),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Skill,
    Cli,
}
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Readiness {
    Ready,
    NeedsSetup,
    Unverified,
}
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    Official,
    LocalDevelopment,
    Other,
    Unknown,
}

const MANIFEST: &str = "relai-extension.json";
const RECEIPT: &str = ".relai-install.json";
const OFFICIAL: &str =
    "https://raw.githubusercontent.com/Kyne0328/rel-ai-extensions/main/catalog.json";
const MAX_SCAN: usize = 384;
const MAX_PACKAGES: usize = 96;
const MAX_FILE: usize = 1024 * 1024;
const MAX_PACKAGE: usize = 8 * MAX_FILE;
const MAX_SCAN_BYTES: usize = 20 * MAX_FILE;

#[derive(Clone, Copy)]
enum Issue {
    Invalid,
    Unverified,
    Unsafe,
}
type Check<T> = Result<T, Issue>;

fn mode_type(st: &Stat) -> FileType {
    FileType::from_raw_mode(st.st_mode)
}
fn owner(st: &Stat, dev: u64) -> bool {
    st.st_uid == rustix::process::geteuid().as_raw() && st.st_dev == dev && st.st_mode & 0o022 == 0
}
fn dir(st: &Stat, dev: u64) -> bool {
    mode_type(st) == FileType::Directory && owner(st, dev) && st.st_nlink != 0
}
fn file(st: &Stat, dev: u64) -> bool {
    mode_type(st) == FileType::RegularFile && owner(st, dev) && st.st_nlink == 1
}
fn stable(a: &Stat, b: &Stat) -> bool {
    (
        a.st_dev,
        a.st_ino,
        a.st_mode,
        a.st_nlink,
        a.st_uid,
        a.st_gid,
        a.st_size,
        a.st_mtime,
        a.st_mtime_nsec,
        a.st_ctime,
        a.st_ctime_nsec,
    ) == (
        b.st_dev,
        b.st_ino,
        b.st_mode,
        b.st_nlink,
        b.st_uid,
        b.st_gid,
        b.st_size,
        b.st_mtime,
        b.st_mtime_nsec,
        b.st_ctime,
        b.st_ctime_nsec,
    )
}
fn get(fd: impl AsFd) -> Check<Stat> {
    fs::fstat(fd).map_err(|_| Issue::Unsafe)
}
fn named(fd: impl AsFd, component: &str) -> Result<Stat, Errno> {
    fs::statat(fd, component, AtFlags::SYMLINK_NOFOLLOW)
}
fn open(fd: impl AsFd, component: &str, flags: O) -> Check<OwnedFd> {
    fs::openat2(
        fd,
        component,
        O::RDONLY | O::NOFOLLOW | O::CLOEXEC | O::NONBLOCK | O::NOCTTY | flags,
        Mode::empty(),
        R::BENEATH | R::NO_SYMLINKS | R::NO_MAGICLINKS | R::NO_XDEV,
    )
    .map_err(|_| Issue::Unsafe)
}
fn unchanged(a: &Stat, b: Result<Stat, Errno>) -> Check<()> {
    if b.is_ok_and(|b| stable(a, &b)) {
        Ok(())
    } else {
        Err(Issue::Unsafe)
    }
}
fn subdir(root: &impl AsFd, name: &str, pre: &Stat, dev: u64) -> Check<OwnedFd> {
    if !dir(pre, dev) {
        return Err(Issue::Unsafe);
    }
    let fd = open(root, name, O::DIRECTORY)?;
    unchanged(pre, fs::fstat(&fd))?;
    Ok(fd)
}
fn read_file(
    root: &impl AsFd,
    name: &str,
    dev: u64,
    max: usize,
    budget: &mut usize,
) -> Check<Option<Vec<u8>>> {
    let st = match named(root, name) {
        Ok(st) => st,
        Err(Errno::NOENT) => return Ok(None),
        Err(_) => return Err(Issue::Unsafe),
    };
    if !file(&st, dev) {
        return Err(Issue::Unsafe);
    }
    let len = usize::try_from(st.st_size).map_err(|_| Issue::Unsafe)?;
    if len > max {
        return Err(Issue::Unverified);
    }
    *budget = budget.checked_sub(len).ok_or(Issue::Unsafe)?;
    let fd = File::from(open(root, name, O::empty())?);
    unchanged(&st, fs::fstat(&fd))?;
    let mut out = Vec::with_capacity(len);
    (&fd)
        .take((len + 1) as u64)
        .read_to_end(&mut out)
        .map_err(|_| Issue::Unsafe)?;
    unchanged(&st, fs::fstat(&fd))?;
    unchanged(&st, named(root, name))?;
    if out.len() != len {
        return Err(Issue::Unsafe);
    }
    Ok(Some(out))
}
fn read_inventory(state: &OwnedFd, seal: &Stat) -> Check<OwnedInventory> {
    let anchor = get(state)?;
    if !stable(&anchor, seal) {
        return Err(Issue::Unsafe);
    }
    let dev = anchor.st_dev;
    if !dir(&anchor, dev) {
        return Err(Issue::Unsafe);
    }
    let pre = match named(state, "extensions") {
        Ok(p) => p,
        Err(Errno::NOENT) => {
            unchanged(&anchor, fs::fstat(state))?;
            if !matches!(named(state, "extensions"), Err(Errno::NOENT)) {
                return Err(Issue::Unsafe);
            }
            return Ok(OwnedInventory::Known {
                index: Index::Absent,
                rows: vec![],
            });
        }
        Err(_) => return Err(Issue::Unsafe),
    };
    let ext = subdir(state, "extensions", &pre, dev)?;
    let mut scan_count = 0;
    let mut candidates = Vec::new();
    for item in Dir::read_from(&ext).map_err(|_| Issue::Unsafe)? {
        let item = item.map_err(|_| Issue::Unsafe)?;
        scan_count += 1;
        if scan_count > MAX_SCAN {
            return Err(Issue::Unsafe);
        }
        let name = item.file_name().to_str().map_err(|_| Issue::Unsafe)?;
        if matches!(name, "." | "..") {
            continue;
        }
        let st = named(&ext, name).map_err(|_| Issue::Unsafe)?;
        if mode_type(&st) == FileType::Symlink {
            return Err(Issue::Unsafe);
        }
        if [".install-", ".backup-", ".operation-"]
            .iter()
            .any(|p| name.starts_with(p))
        {
            return Err(Issue::Unsafe);
        }
        if name.starts_with('.') {
            continue;
        }
        // Never consume stray files as an index or package.
        if mode_type(&st) != FileType::Directory || !id(name) {
            return Err(Issue::Unsafe);
        }
        if candidates.len() >= MAX_PACKAGES {
            return Err(Issue::Unsafe);
        }
        candidates.push((name.to_owned(), st));
    }
    let mut budget = MAX_SCAN_BYTES;
    let mut rows = Vec::new();
    for (name, st) in &candidates {
        let package = subdir(&ext, name, st, dev)?;
        let row = read_package(&package, name, dev, &mut budget);
        unchanged(st, fs::fstat(&package))?;
        unchanged(st, named(&ext, name))?;
        rows.push(match row {
            Ok(row) => row,
            Err(Issue::Invalid) => InstalledRow::Invalid { id: name.clone() },
            Err(Issue::Unverified) => InstalledRow::Unverified { id: name.clone() },
            Err(Issue::Unsafe) => return Err(Issue::Unsafe),
        });
    }
    unchanged(&pre, fs::fstat(&ext))?;
    unchanged(&pre, named(state, "extensions"))?;
    unchanged(&anchor, fs::fstat(state))?;
    rows.sort_by(|a, b| {
        let (an, aid) = a.sort_fields();
        let (bn, bid) = b.sort_fields();
        (an.to_ascii_lowercase(), an, aid).cmp(&(bn.to_ascii_lowercase(), bn, bid))
    });
    Ok(OwnedInventory::Known {
        index: Index::Present,
        rows,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Manifest {
    schema_version: u8,
    id: String,
    name: String,
    version: String,
    description: String,
    kind: Kind,
    compatibility: Compatibility,
    publisher: Publisher,
    repository: String,
    #[serde(default, deserialize_with = "optional_nonnull")]
    homepage: Option<String>,
    permissions: Vec<String>,
    requires: Requires,
    entrypoints: Entrypoints,
    files: Vec<DeclaredFile>,
    #[serde(default, deserialize_with = "optional_nonnull")]
    install: Option<managed::Install>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Compatibility {
    relai: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Publisher {
    name: String,
    #[serde(default, deserialize_with = "optional_nonnull")]
    url: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Requires {
    commands: Vec<String>,
    platforms: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entrypoints {
    skill: String,
    #[serde(default, deserialize_with = "optional_nonnull")]
    command: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeclaredFile {
    path: String,
    sha256: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct InstallReceipt {
    schema_version: u8,
    #[serde(default, deserialize_with = "optional_nonnull")]
    local_development: Option<bool>,
    #[serde(default, deserialize_with = "optional_nonnull")]
    source_directory: Option<String>,
    #[serde(default, deserialize_with = "optional_nonnull")]
    source_id: Option<String>,
    #[serde(default, deserialize_with = "optional_nonnull")]
    repository_url: Option<String>,
    #[serde(default, deserialize_with = "optional_nonnull")]
    manifest_url: Option<String>,
    #[serde(default, deserialize_with = "optional_nonnull")]
    catalog_url: Option<String>,
    #[serde(default, deserialize_with = "optional_nonnull")]
    installed_at: Option<String>,
    #[serde(default, deserialize_with = "optional_nonnull")]
    managed_commands: Option<Vec<String>>,
}

fn optional_nonnull<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(d).map(Some)
}

fn id(s: &str) -> bool {
    (1..=80).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'-'))
}
fn ascii(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && s.bytes().all(|b| (32..=126).contains(&b))
}
fn display(s: &str, max: usize) -> bool {
    // Only display plain text; withhold path-/URL-shaped values rather than exposing host-local names.
    ascii(s, max)
        && !s.contains(['/', '\\'])
        && !s.to_ascii_lowercase().contains("file:")
        && !s
            .split_ascii_whitespace()
            .any(|x| x.as_bytes().get(1) == Some(&b':') && x.as_bytes()[0].is_ascii_alphabetic())
}
fn urlish(s: &str) -> bool {
    ascii(s, 2048)
        && !s.contains([' ', '\\', '@', '#', '?'])
        && s.strip_prefix("https://").is_some_and(|x| {
            x.split('/').next().is_some_and(|host| {
                !host.is_empty()
                    && host.contains('.')
                    && host
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
            })
        })
}
fn command(s: &str) -> bool {
    (1..=100).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-'))
}
fn file_path(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 240
        && s.split('/').count() <= 8
        && s.split('/')
            .all(|part| !part.starts_with('.') && command(part))
        && s != MANIFEST
}
fn lowerhex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
fn displayable_version(s: &str) -> bool {
    ascii(s, 80)
        && semver::Version::parse(s).is_ok_and(|v| {
            [v.major, v.minor, v.patch]
                .iter()
                .all(|n| *n <= 9_007_199_254_740_991)
        })
}
fn read_package(
    package: &OwnedFd,
    name: &str,
    dev: u64,
    budget: &mut usize,
) -> Check<InstalledRow> {
    let m = read_file(package, MANIFEST, dev, 256 * 1024, budget)?.ok_or(Issue::Invalid)?;
    let m: Manifest = serde_json::from_slice(&m).map_err(|_| Issue::Invalid)?;
    if m.id != name
        || m.schema_version != 1
        || m.files.is_empty()
        || m.files.len() > 64
        || m.permissions.len() > 7
        || m.permissions.iter().any(|s| {
            !matches!(
                s.as_str(),
                "workspace.read"
                    | "workspace.write"
                    | "command.execute"
                    | "git"
                    | "network"
                    | "browser"
                    | "computer"
            )
        })
        || m.requires.commands.len() > 20
        || m.requires.commands.iter().any(|c| !command(c))
        || m.requires.platforms.len() > 3
        || m.requires
            .platforms
            .iter()
            .any(|s| !matches!(s.as_str(), "win32" | "darwin" | "linux"))
        || m.entrypoints
            .command
            .as_deref()
            .is_some_and(|c| !command(c))
        || m.kind == Kind::Cli
            && !m.entrypoints.command.as_ref().is_some_and(|c| {
                m.requires.commands.contains(c)
                    && m.permissions.iter().any(|p| p == "command.execute")
            })
        || m.kind == Kind::Skill && m.install.is_some()
    {
        return Err(Issue::Invalid);
    }
    if !display(&m.name, 100)
        || !display(&m.description, 1000)
        || !display(&m.publisher.name, 100)
        || !displayable_version(&m.version)
        || !urlish(&m.repository)
        || m.homepage.as_deref().is_some_and(|u| !urlish(u))
        || m.publisher.url.as_deref().is_some_and(|u| !urlish(u))
        || !ascii(&m.compatibility.relai, 100)
    {
        return Err(Issue::Unverified);
    }
    let mut declared = BTreeSet::new();
    if m.files
        .iter()
        .any(|f| !file_path(&f.path) || !lowerhex(&f.sha256, 64) || !declared.insert(&f.path))
        || !declared.contains(&m.entrypoints.skill)
    {
        return Err(Issue::Invalid);
    }
    if let Some(install) = &m.install {
        if !install.matches_manifest(&m)
            || known_range(&m.compatibility.relai, &semver::Version::new(1, 3, 0)).is_none()
        {
            return Err(Issue::Unverified);
        }
    }
    let mut bytes = 0;
    for f in &m.files {
        let data = read_payload(package, &f.path, dev, budget)?.ok_or(Issue::Invalid)?;
        bytes += data.len();
        if bytes > MAX_PACKAGE {
            return Err(Issue::Unverified);
        }
        if format!("{:x}", Sha256::digest(data)) != f.sha256 {
            return Err(Issue::Invalid);
        }
    }
    let provenance = match read_file(package, RECEIPT, dev, 64 * 1024, budget)? {
        None if m.install.is_some() => return Err(Issue::Unverified),
        None => Provenance::Unknown,
        Some(data) => provenance(&data, &m)?,
    };
    let baseline = semver::Version::new(1, 3, 0);
    // Restrict to a subset with matching npm/Rust SemVer interpretation. No guessed readiness.
    let compatible = known_range(&m.compatibility.relai, &baseline);
    let readiness = if m.install.is_some() {
        Readiness::Unverified
    } else if compatible == Some(false)
        || !m.requires.platforms.is_empty() && !m.requires.platforms.iter().any(|p| p == "linux")
    {
        Readiness::NeedsSetup
    } else if compatible == Some(true) && m.requires.commands.is_empty() {
        Readiness::Ready
    } else {
        Readiness::Unverified
    };
    Ok(InstalledRow::Verified {
        id: m.id,
        name: m.name,
        description: m.description,
        version: m.version,
        kind: m.kind,
        publisher: m.publisher.name,
        permissions: m.permissions,
        readiness,
        provenance,
    })
}
fn known_range(s: &str, v: &semver::Version) -> Option<bool> {
    if s == "*" {
        return Some(true);
    }
    let parts: Vec<_> = s.split(' ').collect();
    if parts.len() > 2 {
        return None;
    }
    let mut ok = true;
    for p in parts {
        let cut = [">=", "<=", "<", ">", "=", "^", "~"]
            .into_iter()
            .find(|sign| p.starts_with(sign));
        let bare = cut.map_or(p, |sign| &p[sign.len()..]);
        if !displayable_version(bare) || bare.contains(['-', '+']) {
            return None;
        }
        let mut atom = String::from(cut.unwrap_or("="));
        atom.push_str(bare);
        ok &= semver::VersionReq::parse(&atom).ok()?.matches(v);
    }
    Some(ok)
}
fn provenance(data: &[u8], manifest: &Manifest) -> Check<Provenance> {
    let r: InstallReceipt = serde_json::from_slice(data).map_err(|_| Issue::Unverified)?;
    let managed = manifest.install.is_some();
    if r.schema_version != 1
        || r.installed_at.as_deref().is_some_and(|s| !ascii(s, 40))
        || r.managed_commands
            .as_ref()
            .is_some_and(|a| a.len() > 20 || (!managed && !a.is_empty()))
    {
        return Err(Issue::Unverified);
    }
    if managed {
        let (Some(commands), Some(_)) = (
            &r.managed_commands,
            r.installed_at
                .as_deref()
                .filter(|v| managed::canonical_commit_time(v)),
        ) else {
            return Err(Issue::Unverified);
        };
        let mut unique = BTreeSet::new();
        if commands.iter().any(|command_name| {
            let normalized = managed::normalize(command_name);
            !command(command_name)
                || normalized.is_empty()
                || managed::reserved(&normalized)
                || !manifest.requires.commands.contains(command_name)
                || !unique.insert(normalized)
        }) {
            return Err(Issue::Unverified);
        }
        if r.local_development != Some(true)
            && (r.source_id.is_none()
                || r.repository_url.is_none()
                || r.manifest_url.is_none()
                || r.catalog_url.is_none())
        {
            return Err(Issue::Unverified);
        }
    }
    if r.local_development == Some(true) {
        if r.source_id.is_some()
            || r.manifest_url.is_some()
            || r.repository_url.is_some()
            || r.catalog_url.is_some()
            || !r
                .source_directory
                .as_deref()
                .is_some_and(|s| !s.is_empty() && s.len() <= 4096)
        {
            return Err(Issue::Unverified);
        }
        return Ok(Provenance::LocalDevelopment);
    }
    if r.source_directory.is_some()
        || r.manifest_url.as_deref().is_some_and(|u| !urlish(u))
        || r.repository_url
            .as_deref()
            .is_some_and(|u| !u.is_empty() && !urlish(u))
    {
        return Err(Issue::Unverified);
    }
    let Some(url) = r.catalog_url.as_deref() else {
        return if r.source_id.is_none() && r.manifest_url.is_none() {
            Ok(Provenance::Unknown)
        } else {
            Err(Issue::Unverified)
        };
    };
    if !urlish(url) {
        return Err(Issue::Unverified);
    }
    let expected = if url == OFFICIAL {
        "official".to_owned()
    } else {
        let hash = format!("{:x}", Sha256::digest(url.as_bytes()));
        format!("source_{}", &hash[..16])
    };
    if r.source_id.as_deref().is_some_and(|s| s != expected) {
        return Err(Issue::Unverified);
    }
    Ok(if url == OFFICIAL {
        Provenance::Official
    } else {
        Provenance::Other
    })
}
fn read_payload(
    root: &OwnedFd,
    path: &str,
    dev: u64,
    budget: &mut usize,
) -> Check<Option<Vec<u8>>> {
    if let Some((name, rest)) = path.split_once('/') {
        let st = match named(root, name) {
            Ok(st) => st,
            Err(Errno::NOENT) => return Ok(None),
            Err(_) => return Err(Issue::Unsafe),
        };
        let child = subdir(root, name, &st, dev)?;
        let data = read_payload(&child, rest, dev, budget);
        unchanged(&st, fs::fstat(&child))?;
        unchanged(&st, named(root, name))?;
        data
    } else {
        read_file(root, path, dev, MAX_FILE, budget)
    }
}

/// Exact opt-in shape needed by a read-only Installed view; no readiness or updates inferred.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum InstalledView {
    Unavailable,
    Available { entries: Vec<InstalledEntry> },
}
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct InstalledEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub kind: Kind,
    pub description: String,
}
impl OwnedInventory {
    pub fn installed_view(self) -> InstalledView {
        let Self::Known { rows, .. } = self else {
            return InstalledView::Unavailable;
        };
        let mut entries = Vec::with_capacity(rows.len());
        for row in rows {
            let InstalledRow::Verified {
                id,
                name,
                version,
                kind,
                description,
                ..
            } = row
            else {
                return InstalledView::Unavailable;
            };
            entries.push(InstalledEntry {
                id,
                name,
                version,
                kind,
                description,
            });
        }
        InstalledView::Available { entries }
    }
}
