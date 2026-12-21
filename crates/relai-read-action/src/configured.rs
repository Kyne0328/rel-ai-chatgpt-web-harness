//! The ordinary live Read dispatcher resolves source selectors inside the
//! authenticated configured Workspace. Selectors can narrow that authority;
//! they never supply a filesystem root or construct an exact-file grant.
use crate::{
    REFUSED,
    directory_walk::{self, Budget, PrivateDirectory},
    handler::{self, ObservationPlan, Observed},
    linux::{self, ConfiguredAliases, EntryAccess},
};
use relai_config_domain::{config::trim, workspace_root};
use serde_json::{Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Read,
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::{Path, PathBuf},
};

const OUTSIDE: &str = "Configured Read source unavailable.";
const FILE_LIMIT: &str = "File exceeds the configured Read byte limit.";
const MAX_BATCH_FILE_BYTES: usize = 32 * 1024 * 1024;

fn profile_path(profile: &File) -> Result<PathBuf, &'static str> {
    let on_disk =
        fs::read_link(format!("/proc/self/fd/{}", profile.as_raw_fd())).map_err(|_| OUTSIDE)?;
    let metadata = profile.metadata().map_err(|_| OUTSIDE)?;
    if !on_disk.is_absolute() || !metadata.is_dir() {
        return Err(OUTSIDE);
    }
    let current = linux::pin(&on_disk)
        .and_then(|file| file.metadata())
        .map_err(|_| OUTSIDE)?;
    if (metadata.dev(), metadata.ino()) != (current.dev(), current.ino()) {
        return Err(OUTSIDE);
    }
    Ok(on_disk)
}

fn overlap(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

fn roots(configured: &Value) -> Result<Vec<PathBuf>, &'static str> {
    let primary = configured["path"].as_str().ok_or(OUTSIDE)?;
    let mut paths = vec![workspace_root(primary, "Workspace path").map_err(|_| OUTSIDE)?];
    let mut seen = BTreeSet::from([paths[0].clone()]);
    if let Some(entries) = configured["sourcePaths"].as_array() {
        for raw in entries {
            let input = raw.as_str().ok_or(OUTSIDE)?;
            if trim(input).is_empty() {
                continue;
            }
            let normalized = workspace_root(input, "Workspace source").map_err(|_| OUTSIDE)?;
            if seen.insert(normalized.clone()) {
                paths.push(normalized);
            }
        }
    }
    Ok(paths)
}

/// Private retained stores must not be reachable from any configured
/// workspace used by another operation. Recheck around retained reads.
pub fn profile_is_exclusive_to_service(config: &Value, profile: &File) -> bool {
    let Ok(profile) = profile_path(profile) else {
        return false;
    };
    config["workspaces"].as_object().is_some_and(|workspaces| {
        workspaces.values().all(|configured| {
            roots(configured).is_ok_and(|roots| {
                roots.iter().all(|root| {
                    !overlap(root, &profile)
                        && fs::canonicalize(root).map_or_else(
                            |e| e.kind() == std::io::ErrorKind::NotFound,
                            |physical| !overlap(&physical, &profile),
                        )
                })
            })
        })
    })
}

fn selection(request: &str) -> Result<(usize, String, String), &'static str> {
    scoped_selection(request, true)
}

fn scoped_selection(request: &str, ordinary: bool) -> Result<(usize, String, String), &'static str> {
    let normalized = handler::range_key(request);
    let (index, relative) = match normalized.strip_prefix("source:") {
        Some(suffix) => {
            let (digits, relative) = suffix.split_once('/').unwrap_or((suffix, ""));
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err("Path must not contain a drive or stream separator.");
            }
            let index = digits
                .parse::<usize>()
                .ok()
                .and_then(|n| n.checked_sub(1))
                .ok_or("Unknown workspace source folder.")?;
            (index, if relative.is_empty() { "." } else { relative })
        }
        None => (0, normalized.as_str()),
    };
    // trim and slash normalization match Read's existing exact consumer.
    // No path chosen by the request expresses an absolute path, alternate
    // stream, or traversal. Refuse display control characters on all systems.
    let relative = trim(relative);
    if relative.starts_with('/')
        || relative.contains(':')
        || relative.chars().any(handler::unsafe_label)
        || !(1..=512).contains(&relative.encode_utf16().count())
        || relative
            .split('/')
            .any(|part| part.is_empty() || part == "..")
        || relative.starts_with("..")
    {
        return Err("Read path is outside the configured workspace or invalid.");
    }
    // Use the same protected-name classification as the stock collection
    // policy, but do not open content to grant a sensitive-path exception.
    if ordinary && (relative.split('/').any(|p| {
        directory_walk::protected(p)
            || matches!(
                p.to_ascii_lowercase().as_str(),
                ".relai" | ".rel-ai-mcp" | ".rel-ai-mcp-state"
            )
    }) || directory_walk::protected(relative))
    {
        return Err("Path touches a blocked sensitive path.");
    }
    let display = match (index, relative) {
        (0, path) => path.to_owned(),
        (n, ".") => format!("source:{}", n + 1),
        (n, path) => format!("source:{}/{path}", n + 1),
    };
    Ok((index, relative.to_owned(), display))
}

struct HeldSource {
    physical: PathBuf,
    dir: File,
}

impl HeldSource {
    fn open(raw: &Path, primary: Option<&Path>, profile: &Path) -> Result<Self, &'static str> {
        let physical = fs::canonicalize(raw).map_err(|_| OUTSIDE)?;
        if primary.is_some_and(|selected| selected != physical) || overlap(&physical, profile) {
            return Err(OUTSIDE);
        }
        workspace_root(
            physical.to_str().ok_or(OUTSIDE)?,
            "Resolved Workspace source",
        )
        .map_err(|_| OUTSIDE)?;
        Self::pin(&physical).map_err(|_| OUTSIDE)
    }

    fn pin(physical: &Path) -> std::io::Result<Self> {
        Ok(Self {
            physical: physical.to_owned(),
            dir: linux::pin(physical)?,
        })
    }

    fn configured_aliases<'a>(
        &'a self,
        raw: &'a Path,
        profile: &'a Path,
        private_paths: Option<&'a [PathBuf]>,
    ) -> Option<ConfiguredAliases<'a>> {
        Some(ConfiguredAliases {
            raw_source: raw,
            physical_source: &self.physical,
            profile,
            private_paths: private_paths.filter(|paths| !paths.is_empty())?,
        })
    }

    fn still_names(&self, raw: &Path) -> bool {
        let identity = |m: fs::Metadata| (m.dev(), m.ino());
        fs::canonicalize(raw).is_ok_and(|now| now == self.physical)
            && linux::pin(&self.physical)
                .and_then(|dir| dir.metadata())
                .map(identity)
                .ok()
                .zip(self.dir.metadata().map(identity).ok())
                .is_some_and(|(now, held)| now == held)
    }
}

/// A Reveal observes identity only; no file contents cross into the action.
pub struct ConfiguredRevealPath {
    raw_source: PathBuf,
    source: HeldSource,
    selection: PathBuf,
    physical: PathBuf,
    entry: File,
    target: (u64, u64, bool),
}

impl ConfiguredRevealPath {
    /// Pass a duplicate of the retained, identity-only O_PATH descriptor to
    /// the desktop portal. Never reopen an unchecked pathname for this handoff.
    pub fn portal_target(&self) -> Result<std::os::fd::BorrowedFd<'_>, &'static str> {
        self.verify()?;
        Ok(std::os::fd::AsFd::as_fd(&self.entry))
    }

    pub fn verify(&self) -> Result<&Path, &'static str> {
        let in_source = self.physical.strip_prefix(&self.source.physical).map_err(|_| OUTSIDE)?;
        let in_source = if in_source.as_os_str().is_empty() { Path::new(".") } else { in_source };
        let stamp = |m: fs::Metadata| (m.dev(), m.ino(), m.is_dir());
        if !self.source.still_names(&self.raw_source)
            || fs::canonicalize(&self.selection).as_ref().ok() != Some(&self.physical)
            || self.entry.metadata().map(stamp).ok() != Some(self.target)
            || linux::pin_reveal_entry(&self.source.dir, in_source)
                .and_then(|fd| fd.metadata()).map(stamp).ok() != Some(self.target)
        {
            return Err(OUTSIDE);
        }
        Ok(&self.selection)
    }
}

/// The primary configured descriptor remains pinned from Rust admission
/// through queueing, actual Read and disclosure. It cannot be reselected by
/// the transport while an action waits for its execution permit.
pub struct ConfiguredReadRoot {
    raw: PathBuf,
    profile: PathBuf,
    primary: HeldSource,
}

impl ConfiguredReadRoot {
    pub fn admit(
        configured: &Value,
        canonical_primary: &Path,
        profile: &File,
    ) -> Result<Self, &'static str> {
        let raw = roots(configured)?.into_iter().next().ok_or(OUTSIDE)?;
        let state = profile_path(profile)?;
        let primary = HeldSource::open(&raw, Some(canonical_primary), &state)?;
        let out = Self {
            raw,
            profile: state,
            primary,
        };
        out.verify(profile)?;
        Ok(out)
    }

    pub fn verify(&self, profile: &File) -> Result<(), &'static str> {
        if self.primary.still_names(&self.raw) && profile_path(profile)? == self.profile {
            Ok(())
        } else {
            Err(OUTSIDE)
        }
    }


    /// Pin the stock-authorized configured selector without reading the item.
    pub fn prepare_reveal_path(
        &self,
        configured: &Value,
        profile: &File,
        private_paths: &[PathBuf],
        name: &str,
        identity: (u64, u64, bool),
    ) -> Result<ConfiguredRevealPath, &'static str> {
        self.verify(profile)?;
        let sources = roots(configured)?;
        let (index, relative) = match name.strip_prefix("source:") {
            Some(suffix) => {
                let (digits, path) = suffix.split_once('/').unwrap_or((suffix, "."));
                let number = digits.parse::<usize>().ok()
                    .filter(|n| *n >= 2 && n.to_string() == digits).ok_or(OUTSIDE)?;
                (number - 1, path)
            }
            None => (0, name),
        };
        if !(1..=512).contains(&relative.encode_utf16().count())
            || relative.contains([':', '\\', '\0'])
            || relative.split('/').any(|part| part.is_empty() || part == "..")
            || sources.first() != Some(&self.raw) {
            return Err(OUTSIDE);
        }
        let raw_source = sources.get(index).ok_or(OUTSIDE)?.clone();
        let source = HeldSource::open(&raw_source, (index == 0).then_some(self.primary.physical.as_path()), &self.profile)?;
        let selection = relai_config_domain::lexical_absolute(&source.physical.join(relative));
        if !selection.starts_with(&source.physical) { return Err(OUTSIDE); }
        let physical = fs::canonicalize(&selection).map_err(|_| OUTSIDE)?;
        let in_source = physical.strip_prefix(&source.physical).map_err(|_| OUTSIDE)?;
        let protected = direct::protected_paths(&self.profile, private_paths)?;
        // Keep the host's existing sensitive-item classification. Here, pin
        // physical containment and exclude independently private owner data.
        if protected.iter().any(|p| selection.starts_with(p) || physical.starts_with(p)) {
            return Err(OUTSIDE);
        }
        let in_source = if in_source.as_os_str().is_empty() { Path::new(".") } else { in_source };
        let entry = linux::pin_reveal_entry(&source.dir, in_source).map_err(|_| OUTSIDE)?;
        let meta = entry.metadata().map_err(|_| OUTSIDE)?;
        if !(meta.is_file() || meta.is_dir())
            || (meta.dev(), meta.ino(), meta.is_dir()) != identity {
            return Err(OUTSIDE);
        }
        let selected = ConfiguredRevealPath { raw_source, source, selection, physical, entry, target: identity };
        selected.verify()?;
        self.verify(profile)?;
        Ok(selected)
    }

    /// The mutation owner must use this same primary, not merely a freshly
    /// resolved directory with the same spelling.
    pub fn verify_tidy_root(&self, profile: &File, root: &File) -> Result<(), &'static str> {
        self.verify(profile)?;
        let held = self.primary.dir.metadata().map_err(|_| OUTSIDE)?;
        let current = root.metadata().map_err(|_| OUTSIDE)?;
        if (held.dev(), held.ino()) != (current.dev(), current.ino()) {
            return Err(OUTSIDE);
        }
        Ok(())
    }

    /// Only candidate metadata leaves the descriptor owner. The untracked
    /// labels are Git observations, not a new filesystem grant; both the
    /// active task's ownership and the path policy must have been checked.
    pub fn tidy_candidate(
        &self,
        profile: &File,
        private_paths: &[PathBuf],
        label: &str,
    ) -> Result<(String, u64, i64, i64), &'static str> {
        const REFUSE: &str = "file unavailable";
        self.verify(profile)?;
        let protected = direct::protected_paths(&self.profile, private_paths)?;
        if !crate::ordinary_navigation_label(label)
            || direct::blocked(&self.primary.physical.join(label), &protected)
        {
            return Err(REFUSE);
        }
        let result = linux::tidy_candidate(&self.primary.dir, label);
        self.verify(profile)?;
        result
    }

    /// Pin exactly one configured upload source for the duration of the
    /// attributed browser assignment. No file contents, handles or host paths
    /// cross the private action channel. Alias and file stamps are checked
    /// again after the driver acknowledges the one-shot assignment.
    pub fn with_browser_upload(
        &self,
        name: &str,
        configured: &Value,
        profile: &File,
        private_paths: &[PathBuf],
        assign: impl FnOnce(&fs::Metadata) -> Result<(), &'static str>,
    ) -> Result<u64, &'static str> {
        self.verify(profile)?;
        let sources = roots(configured)?;
        let (index, relative, label) = scoped_selection(name, false)?;
        if sources.first() != Some(&self.raw) || name != label {
            return Err(OUTSIDE);
        }
        let raw = sources.get(index).ok_or(OUTSIDE)?;
        let secondary;
        let source = if index == 0 {
            &self.primary
        } else {
            secondary = HeldSource::open(raw, None, &self.profile)?;
            &secondary
        };
        let protected = direct::protected_paths(&self.profile, private_paths)?;
        if direct::upload_private(&source.physical.join(&relative), &protected)
            || direct::upload_private(&raw.join(&relative), &protected)
        {
            return Err(OUTSIDE);
        }
        let bytes = linux::observe_configured_entry(
            &source.dir,
            &relative,
            EntryAccess::BrowserUpload(source.configured_aliases(
                raw, &self.profile, Some(private_paths),
            )),
            |_, info, _| {
                if !info.is_file() || info.len() > 9_007_199_254_740_991 || !source.still_names(raw) {
                    return Err(OUTSIDE);
                }
                assign(info)?;
                Ok(info.len())
            },
        )?;
        if !source.still_names(raw) {
            return Err(OUTSIDE);
        }
        self.verify(profile)?;
        Ok(bytes)
    }

    /// Borrow the existing configured root, and pin secondary roots only
    /// during the admitted search. No name comes from a query, and neither
    /// a descriptor nor a backend can leave this owner callback.
    pub fn with_search_sources(
        &self,
        configured: &Value,
        profile: &File,
        private_paths: &[PathBuf],
        run: impl FnOnce(&[(&Path, &File)], &BTreeSet<PathBuf>) -> Result<Value, &'static str>,
    ) -> Result<Value, &'static str> {
        self.verify(profile)?;
        let names = roots(configured)?;
        if names.first() != Some(&self.raw) || names.len() > 100 {
            return Err(OUTSIDE);
        }
        let protected = direct::protected_paths(&self.profile, private_paths)?;
        let others = names.iter().skip(1)
            .map(|path| HeldSource::open(path, None, &self.profile))
            .collect::<Result<Vec<_>, _>>()?;
        let held = std::iter::once(&self.primary).chain(others.iter())
            .map(|source| (source.physical.as_path(), &source.dir))
            .collect::<Vec<_>>();
        let result = run(&held, &protected);
        self.verify(profile)?;
        if !names.iter().skip(1).zip(&others).all(|(raw, held)| held.still_names(raw)) {
            return Err(OUTSIDE);
        }
        result
    }


    /// Keep primary and secondary source directories pinned for the entire
    /// installed Snapshot. No caller outside this closure receives a handle.
    pub fn with_snapshot_sources<T>(
        &self,
        configured: &Value,
        inspect: impl FnOnce(Vec<PathBuf>) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        let selected = roots(configured)?;
        if selected.first() != Some(&self.raw) || !self.primary.still_names(&self.raw) {
            return Err(OUTSIDE);
        }
        let held = selected.iter().skip(1)
            .map(|path| HeldSource::open(path, None, &self.profile))
            .collect::<Result<Vec<_>,_>>()?;
        let paths = std::iter::once(&self.primary).chain(held.iter())
            .map(|source| source.physical.clone()).collect();
        let result = inspect(paths);
        if !std::iter::once(&self.primary).chain(held.iter())
            .zip(selected.iter()).all(|(source, raw)| source.still_names(raw)) {
            return Err(OUTSIDE);
        }
        result
    }

    /// Consume ordinary files/ranges, live directories, and secondary sources
    /// through the one existing Read planner.
    pub fn read_text(
        &self,
        args: &Map<String, Value>,
        alias: &str,
        configured: &Value,
        profile: &File,
        connector: bool,
        private_paths: Option<&[PathBuf]>,
    ) -> Result<Value, &'static str> {
        self.verify(profile)?;
        let source_paths = roots(configured)?;
        if source_paths.first() != Some(&self.raw) {
            return Err(OUTSIDE);
        }
        let exclusions: Vec<String> = configured["context"]["excludePaths"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| v.as_str().map(str::to_owned).ok_or(REFUSED))
            .collect::<Result<_, _>>()?;
        let mut sources = BTreeMap::new();
        let mut budget = ReadBudget::default();
        let result =
            handler::call_configured_streaming(args, alias, connector, |requested, options| {
                let (index, relative, label) = selection(requested)?;
                let raw = source_paths
                    .get(index)
                    .ok_or_else(|| format!("Unknown workspace source folder {}.", index + 1))?;
                let source: &HeldSource = if index == 0 {
                    &self.primary
                } else {
                    match sources.entry(index) {
                        std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                        std::collections::btree_map::Entry::Vacant(e) => {
                            e.insert(HeldSource::open(raw, None, &self.profile)?)
                        }
                    }
                };
                read_entry(
                    source,
                    &relative,
                    label,
                    options,
                    &mut budget,
                    Collection::Workspace {
                        exclude: &exclusions,
                        aliases: source.configured_aliases(raw, &self.profile, private_paths),
                    },
                )
                .map_err(str::to_owned)
            })?;
        // All sources and the installed state-root identity are revalidated before
        // releasing the batch. We never retry against a different source or owner.
        if !sources
            .iter()
            .all(|(&index, source)| source.still_names(&source_paths[index]))
        {
            return Err(OUTSIDE);
        }
        self.verify(profile)?;
        Ok(result)
    }

    /// Read one named skill through the stock project → verified extension →
    /// approved user precedence. The roots are derived from the already-held
    /// workspace/state descriptors and the process-selected home; no request
    /// field can supply a catalog path or extension record.
    pub fn read_named_skill(
        &self,
        args: &Map<String, Value>,
        alias: &str,
        profile: &File,
        application_version: &str,
    ) -> Result<Value, &'static str> {
        self.verify(profile)?;
        crate::validate_installed_skill_arguments(args, Some(alias), false)?;
        let home = relai_config_domain::ConfigLocation::from_process()
            .map_err(|_| OUTSIDE)?
            .home()
            .to_owned();
        let requested = args
            .get("skill")
            .and_then(Value::as_str)
            .ok_or("INVALID_TOOL_ARGUMENTS")?;
        let max_bytes = args
            .get("maxBytes")
            .and_then(Value::as_f64)
            .map(|value| value as usize)
            .unwrap_or(crate::MAX_INSTALLED_NAMED_SKILL_BYTES);
        let result = crate::call_installed_named_skill(
            &self.primary.physical.join(".agents/skills"),
            &self.profile.join("extensions"),
            &home.join(".agents/skills"),
            application_version,
            alias,
            requested,
            max_bytes,
        )?
        .ok_or("Project skill unavailable.")?;
        self.verify(profile)?;
        Ok(result)
    }
}

enum Collection<'a> {
    Workspace {
        exclude: &'a [String],
        aliases: Option<ConfiguredAliases<'a>>,
    },
    Direct {
        selected: &'a Path,
        protected: &'a BTreeSet<PathBuf>,
    },
}

struct ReadBudget {
    directory: Budget,
    buffered: usize,
    scan_deadline: std::time::Instant,
}

impl Default for ReadBudget {
    fn default() -> Self {
        Self {
            directory: Budget::default(),
            buffered: MAX_BATCH_FILE_BYTES,
            // The installed parent cancels at the actual request/queue
            // deadline. Keep an outer monotonic ceiling for synchronous
            // native callers which do not run in that child lifecycle.
            scan_deadline: std::time::Instant::now() + std::time::Duration::from_secs(60),
        }
    }
}

/// Render either an authorized project-relative or explicitly opted-in direct
/// entry through the same stable descriptor, content and directory limits.
fn read_entry(
    source: &HeldSource,
    relative: &str,
    label: String,
    options: ObservationPlan<'_>,
    budget: &mut ReadBudget,
    collection: Collection<'_>,
) -> Result<Observed, &'static str> {
    let (access, exclude, private) = match collection {
        Collection::Workspace { exclude, aliases } => (EntryAccess::Workspace(aliases), exclude, None),
        Collection::Direct {
            selected,
            protected,
        } => (
            EntryAccess::DirectLocal,
            &[][..],
            Some((selected, protected)),
        ),
    };
    let direct_bases = private.map(|(base, _)| [base]);
    let direct_private = private
        .zip(direct_bases.as_ref())
        .map(|((_, protected), bases)| PrivateDirectory { bases, protected });
    linux::observe_configured_entry(&source.dir, relative, access, |open, info, alias_private| {
        if info.is_dir() {
            let item = directory_walk::list_configured(
                open,
                &label,
                options.directory_limit,
                exclude,
                &mut budget.directory,
                alias_private.or(direct_private),
            )?;
            return Ok(Observed::Directory(item));
        }
        let len = usize::try_from(info.len()).map_err(|_| FILE_LIMIT)?;
        if len >= relai_ordinary_read::INSTALLED_STREAM_AT {
            return options.observe_stream(&mut &*open, len, label, budget.scan_deadline);
        }
        if len > budget.buffered {
            return Err(FILE_LIMIT);
        }
        budget.buffered -= len;
        let mut bytes = Vec::with_capacity(len);
        open.take(info.len() + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "File unavailable.")?;
        if bytes.len() != len {
            return Err("File changed while reading; retry for a consistent snapshot.");
        }
        Ok(Observed::File {
            label: Some(label),
            bytes,
        })
    })
}

#[path = "snapshot_paths.rs"]
mod snapshot_paths;
pub use snapshot_paths::SnapshotPaths;

#[path = "direct_filesystem.rs"]
mod direct;
pub use direct::{DIRECT_ALIAS, DirectReadScope};
pub(super) use direct::{blocked, protected_paths, upload_private};

pub const MAX_CONFIGURED_ARTIFACT_BYTES: u64 = 100 * 1024 * 1024;

pub enum ArtifactRequest<'a> {
    Issue,
    Redeem { bytes: u64, sha256: &'a str },
}

pub struct ConfiguredArtifact {
    pub label: String,
    pub bytes: u64,
    pub sha256: String,
    pub blob: Option<String>,
}

impl ConfiguredReadRoot {
    /// Issue/redeem an exact file through the same descriptor authority as text.
    pub fn artifact(
        &self,
        name: &str,
        configured: &Value,
        profile: &File,
        request: ArtifactRequest<'_>,
        private_paths: Option<&[PathBuf]>,
    ) -> Result<ConfiguredArtifact, &'static str> {
        use crate::{ARTIFACT_UNAVAILABLE, artifact_descriptor};
        self.verify(profile)?;
        let source_paths = roots(configured)?;
        if source_paths.first() != Some(&self.raw) {
            return Err(ARTIFACT_UNAVAILABLE);
        }
        let (index, relative, label) = selection(name)?;
        let raw = source_paths.get(index).ok_or(OUTSIDE)?;
        let secondary;
        let source = if index == 0 {
            &self.primary
        } else {
            secondary = HeldSource::open(raw, None, &self.profile)?;
            &secondary
        };
        let (bytes, sha256, blob) = linux::observe_configured_entry(
            &source.dir,
            &relative,
            EntryAccess::WorkspaceArtifact(source.configured_aliases(
                raw, &self.profile, private_paths,
            )),
            |open, info, _| {
                if !info.is_file() {
                    return Err(ARTIFACT_UNAVAILABLE);
                }
                match request {
                    ArtifactRequest::Issue => {
                        let observed = artifact_descriptor::inspect(
                            open,
                            info.len(),
                            MAX_CONFIGURED_ARTIFACT_BYTES,
                        )?;
                        Ok((observed.bytes, observed.sha256, None))
                    }
                    ArtifactRequest::Redeem { bytes, sha256 } => {
                        let observed = artifact_descriptor::redeem(
                            open,
                            bytes,
                            sha256,
                            MAX_CONFIGURED_ARTIFACT_BYTES,
                        )?;
                        Ok((observed.bytes, observed.sha256, Some(observed.base64)))
                    }
                }
            },
        )?;
        if !source.still_names(raw) {
            return Err(ARTIFACT_UNAVAILABLE);
        }
        self.verify(profile)?;
        Ok(ConfiguredArtifact {
            label,
            bytes,
            sha256,
            blob,
        })
    }
}

#[cfg(test)]
#[test]
fn desktop_reveal_pins_exact_file_directory_secondary_and_refuses_replacement() {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("primary");
    let secondary = tmp.path().join("secondary");
    let state = tmp.path().join("state");
    let outside = tmp.path().join("outside");
    for path in [&primary, &secondary, &state] {
        fs::create_dir(path).unwrap();
    }
    let subdirectory = secondary.join("reveal # directory");
    fs::create_dir(&subdirectory).unwrap();
    let leaf = primary.join("file.txt");
    fs::write(&leaf, b"old immutable test item").unwrap();
    fs::write(&outside, b"not a configured workspace item").unwrap();
    symlink(&outside, primary.join("escape.txt")).unwrap();
    let inside_alias = primary.join("inside.txt");
    symlink(&leaf, &inside_alias).unwrap();
    let profile = linux::pin(&state).unwrap();
    let config = serde_json::json!({"path": primary, "sourcePaths": [secondary]});
    let root = ConfiguredReadRoot::admit(&config, &primary, &profile).unwrap();
    let identity = |path: &Path| {
        let metadata = fs::metadata(path).unwrap();
        (metadata.dev(), metadata.ino(), metadata.is_dir())
    };
    let prepare = |label, stamp| root.prepare_reveal_path(&config, &profile, &[], label, stamp);
    let exact = prepare("file.txt", identity(&leaf)).unwrap();
    assert_eq!(exact.verify().unwrap(), leaf);
    assert_eq!(prepare("inside.txt", identity(&leaf)).unwrap().verify().unwrap(), inside_alias);
    assert_eq!(
        prepare("source:2/reveal # directory", identity(&subdirectory)).unwrap().verify().unwrap(),
        subdirectory
    );
    assert!(prepare("file.txt", identity(&subdirectory)).is_err());
    assert!(prepare("escape.txt", identity(&outside)).is_err());
    assert!(prepare("../outside", identity(&outside)).is_err());
    fs::rename(&leaf, primary.join("displaced.txt")).unwrap();
    fs::write(&leaf, b"new different item at exactly the same name").unwrap();
    assert!(exact.verify().is_err());
}
