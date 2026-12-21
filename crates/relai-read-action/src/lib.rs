//! Canonical exact-grant Rust Read handler. The caller supplies independently authorized
//! startup configuration, never request-selected roots or grants. Ordinary files and
//! label-only directories are supported. This is not the full released JS Read contract.
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};
#[cfg(target_os = "linux")]
mod directory_walk;
#[cfg(target_os = "linux")]
pub use directory_walk::call_admitted_directory;
mod handler;
pub mod file_projection;
pub mod retained_cursor;
#[cfg(target_os = "linux")]
mod descriptor_files;
#[cfg(target_os = "linux")]
mod artifact_descriptor;
#[cfg(target_os = "linux")]
mod descriptor_observation;
#[cfg(target_os = "linux")]
pub use artifact_descriptor::{
    ARTIFACT_STALE, ArtifactBlob, ArtifactDigest, MAX_ARTIFACT_DESCRIPTOR_BYTES,
    inspect_artifact_descriptor, read_artifact_descriptor,
};
#[cfg(target_os = "linux")]
mod retained_output;
#[cfg(target_os = "linux")]
pub use retained_output::{
    RetainedSelection, read_profile_retained_output, read_retained_output,
    valid_reference as valid_retained_output_ref,
};
#[cfg(target_os = "linux")]
pub use descriptor_files::call_installed_descriptor_files;
mod project_skill;
mod installed_extension;
pub use installed_extension::{
    call_installed_extension_skill, ExtensionAuthorityError, InstalledExtensionPolicy,
    VerifiedExtensionSkill,
};
#[cfg(target_os = "linux")]
mod installed_project_skill;
#[cfg(target_os = "linux")]
pub use installed_project_skill::call_installed_project_skill;
#[cfg(target_os = "linux")]
pub use installed_project_skill::{
    call_installed_local_skill_at, call_installed_named_skill, validate_installed_skill_arguments,
    LocalCatalog, snapshot_prefix_wire, snapshot_skill_fields,
};
mod sources;
#[cfg(target_os = "linux")]
pub use sources::installed_secondary_suffix;
#[cfg(target_os = "linux")]
mod stdio;
#[cfg(target_os = "linux")]
mod workspace_selector;
#[cfg(target_os = "linux")]
pub use handler::check_configured_arguments;
pub use handler::{
    MAX_TEXT_PER_CALL, NAME, configured_default_read_bytes, ordinary, ordinary_navigation_label,
};
#[cfg(target_os = "linux")]
pub use stdio::{ARTIFACT_PREFIX, ARTIFACT_UNAVAILABLE, StdioReadSession};
#[cfg(feature = "single-window-scan")]
pub mod large_range_scan;
#[cfg(not(feature = "single-window-scan"))]
mod large_range_scan;
#[cfg(target_os = "linux")]
mod configured;
#[cfg(target_os = "linux")]
pub use configured::{
    ArtifactRequest, ConfiguredReadRoot, ConfiguredRevealPath, DIRECT_ALIAS, DirectReadScope, SnapshotPaths,
    MAX_CONFIGURED_ARTIFACT_BYTES, profile_is_exclusive_to_service,
};
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::with_review_checkpoint;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{verify_local_macos_directory, with_resident_macos_io};
#[cfg(target_os = "linux")]
const MAX_BYTES: u64 = MAX_TEXT_PER_CALL as u64;
const REFUSED: &str = "Read denied or file unavailable.";

// The installed named action selects a raw SKILL.md prefix before lossy
// decoding. This is separate from ordinary Read and the older sidecar.
const MAX_INSTALLED_NAMED_SKILL_BYTES: usize = 512 * 1024;
// One selected prefix can take six JSON bytes per raw byte. Reserve room
// for bounded labels, metadata and the short preview; public compaction
// still belongs to the common MCP formatter, not this private envelope.
const MAX_INSTALLED_NAMED_SKILL_JSON_BYTES: usize = 6 * MAX_INSTALLED_NAMED_SKILL_BYTES + 16 * 1024;

#[derive(Clone, Copy)]
pub enum ReadHint {
    Public,
    Preview,
}
impl ReadHint {
    fn tool(self) -> &'static str {
        match self {
            Self::Public => NAME,
            Self::Preview => "relai_preview_read",
        }
    }
}

pub fn render_read_item(
    bytes: &[u8],
    path: &str,
    start: Option<u64>,
    end: Option<u64>,
    max: usize,
    guidance: ReadHint,
) -> Result<(Value, usize, bool), &'static str> {
    let receipt = relai_ordinary_read::render_bytes(bytes, start, end, max).map_err(|_| REFUSED)?;
    Ok(read_item_from_receipt(receipt, path, guidance))
}

fn read_item_from_receipt(
    receipt: relai_ordinary_read::Receipt,
    path: &str,
    guidance: ReadHint,
) -> (Value, usize, bool) {
    let truncated = receipt.truncated;
    let returned = receipt.returned_bytes;
    let line_count = receipt.line_count;
    let mut item = file_projection::metadata(
        receipt.bytes as u64,
        returned as u64,
        line_count,
        truncated,
        receipt.line_range.as_ref(),
        guidance,
    );
    item["path"] = json!(path);
    item["sha256"] = json!(receipt.sha256);
    item["content"] = json!(receipt.content);
    (item, returned, truncated)
}

/// Same bounded, display-safe alias grammar for private stdio resources and project skills.
pub fn eligible_resource_alias(alias: &str) -> bool {
    (1..=80).contains(&alias.len())
        && alias == alias.trim()
        && !matches!(alias, "." | "..")
        && alias
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" ._-".contains(&b))
}

/// Read-only authority over a pinned workspace and a finite set of exact paths.
/// No public method exposes the underlying directory descriptor.
pub struct ReadGrant {
    alias: String,
    paths: BTreeSet<String>,
    #[cfg(target_os = "linux")]
    root: std::fs::File,
    #[cfg(windows)]
    windows_root: relai_config_domain::PinnedWindowsDirectory,
    #[cfg(target_os = "macos")]
    macos_root: macos::Root,
    #[cfg(target_os = "linux")]
    workspace_selectors: workspace_selector::OwnerWorkspaceSelectors,
    #[cfg(target_os = "linux")]
    secondary: Option<sources::Sources>,
    #[cfg(target_os = "linux")]
    directories: Option<directory_walk::Grants>,
}
impl ReadGrant {
    /// The host, not the MCP request, must authorize this root and each grant.
    pub fn new(
        alias: &str,
        configured_root: &Path,
        paths: Vec<String>,
    ) -> Result<Self, &'static str> {
        Self::new_with_sources(alias, configured_root, &[], paths)
    }

    /// `configured_sources` is the normalized, ordered config vector (primary
    /// first), not a request argument. Only explicitly granted source:N files
    /// select secondary descriptors. Other tools see only `paths()`, the
    /// primary grant, and cannot open secondary paths through raw observers.
    pub fn new_with_sources(
        alias: &str,
        configured_root: &Path,
        configured_sources: &[std::path::PathBuf],
        paths: Vec<String>,
    ) -> Result<Self, &'static str> {
        if paths.is_empty() {
            return Err("Grant requires one configured alias and 1 to 100 exact paths.");
        }
        Self::build(alias, configured_root, configured_sources, paths)
    }

    /// Also allow exact primary directory prompts to enumerate their metadata.
    /// Descendant paths still need separate exact file grants for content.
    #[cfg(target_os = "linux")]
    pub fn new_local_stdio(
        alias: &str,
        configured_root: &Path,
        configured_sources: &[std::path::PathBuf],
        files: Vec<String>,
        directories: Vec<String>,
        exclusions: Vec<String>,
    ) -> Result<Self, &'static str> {
        if directories.is_empty() {
            return Self::new_with_sources(alias, configured_root, configured_sources, files);
        }
        if directories.len() > 16 || directories.len() + files.len() > 100 {
            return Err("Too many explicit directory Read grants.");
        }
        let mut grant = Self::build(alias, configured_root, configured_sources, files)?;
        let directories = directory_walk::Grants::new(directories, exclusions)?;
        if !grant.paths.is_disjoint(&directories.paths) {
            return Err("One label cannot grant both a file and a directory.");
        }
        grant.directories = Some(directories);
        Ok(grant)
    }

    fn build(
        alias: &str,
        configured_root: &Path,
        configured_sources: &[std::path::PathBuf],
        paths: Vec<String>,
    ) -> Result<Self, &'static str> {
        if alias.is_empty() || !configured_root.is_absolute() || paths.len() > 100 {
            return Err("Grant requires one configured alias and 1 to 100 exact paths.");
        }
        let mut set = std::collections::BTreeSet::new();
        let mut qualified = BTreeSet::new();
        for path in paths {
            if path.starts_with("source:") {
                if configured_sources.is_empty()
                    || sources::qualified(&path).is_none()
                    || !qualified.insert(path)
                {
                    return Err("Invalid or duplicate secondary Read grant.");
                }
                continue;
            }
            if path.len() > 4096
                || path.contains(['\\', ':'])
                || path.chars().any(char::is_control)
                || path.split('/').any(|part| {
                    part.is_empty()
                        || part == "."
                        || part == ".."
                        || part.eq_ignore_ascii_case(".git")
                })
                || !set.insert(path)
            {
                return Err("Invalid or duplicate grant path.");
            }
        }
        #[cfg(target_os = "linux")]
        {
            let root = linux::pin(configured_root).map_err(|_| "Grant workspace unavailable.")?;
            Ok(Self {
                alias: alias.into(),
                secondary: sources::Sources::pin(
                    configured_root,
                    configured_sources,
                    &set,
                    qualified,
                )?,
                workspace_selectors: workspace_selector::OwnerWorkspaceSelectors::default(),
                directories: None,
                paths: set,
                root,
            })
        }
        #[cfg(windows)]
        {
            if !configured_sources.is_empty() || !qualified.is_empty() || set.is_empty()
                || !eligible_resource_alias(alias) || !set.iter().all(|p| handler::ordinary(p))
            {
                return Err("Windows requires an exact workspace alias and explicitly granted ordinary files.");
            }
            let windows_root = relai_config_domain::PinnedWindowsDirectory::pin(configured_root)
                .map_err(|_| "Grant workspace unavailable.")?;
            Ok(Self { alias: alias.into(), paths: set, windows_root })
        }
        #[cfg(target_os = "macos")]
        {
            if !configured_sources.is_empty()
                || !qualified.is_empty()
                || set.is_empty()
                || !eligible_resource_alias(alias)
                || !set.iter().all(|p| p.is_ascii() && handler::ordinary(p))
            {
                return Err(
                    "macOS requires an exact workspace alias and explicitly granted ordinary files.",
                );
            }
            let macos_root =
                macos::Root::pin(configured_root).map_err(|_| "Grant workspace unavailable.")?;
            Ok(Self {
                alias: alias.into(),
                paths: set,
                macos_root,
            })
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        {
            Err("The read grant is unsupported on this platform.")
        }
    }

    #[cfg(windows)]
    pub fn windows_stdio_tool(&self) -> Value {
        // The common parser's file-only shape has no directory, resource or
        // spill fields. This is local stdio and does not invoke a connector.
        handler::tool(true)
    }

    #[cfg(windows)]
    pub fn call_windows_stdio(&self, args: &serde_json::Map<String, Value>) -> Result<Value, &'static str> {
        handler::call(args, &self.alias, &self.paths, true, |path| {
            let selected = self.paths.get(path).ok_or(REFUSED)?;
            self.windows_root.read(selected, MAX_TEXT_PER_CALL as u64).map_err(|_| REFUSED)
        })
    }
    /// Snapshot observes only this existing exact primary file grant. This
    /// does not provide a directory descriptor or extend the normal Read cap.
    #[cfg(any(target_os = "macos", windows))]
    pub fn read_primary_snapshot_prefix(
        &self,
        path: &str,
        file_limit: u64,
        prefix_limit: usize,
    ) -> std::io::Result<(Vec<u8>, u64)> {
        let exact = self
            .paths
            .get(path)
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::PermissionDenied, REFUSED))?;
        #[cfg(windows)]
        {
            self.windows_root.read_snapshot_prefix(exact, file_limit, prefix_limit)
        }
        #[cfg(target_os = "macos")]
        {
            self.macos_root.read_prefix(
                exact, file_limit.min(MAX_TEXT_PER_CALL as u64), prefix_limit.min(8_000),
            )
        }
    }

    #[cfg(target_os = "macos")]
    pub fn macos_stdio_tool(&self) -> Value {
        handler::tool(true)
    }

    #[cfg(target_os = "macos")]
    pub fn call_macos_stdio(
        &self,
        args: &serde_json::Map<String, Value>,
    ) -> Result<Value, &'static str> {
        handler::call(args, &self.alias, &self.paths, true, |path| {
            let selected = self.paths.get(path).ok_or(REFUSED)?;
            self.macos_root
                .read(selected, MAX_TEXT_PER_CALL as u64)
                .map_err(|_| REFUSED)
        })
    }

    #[cfg(target_os = "linux")]
    fn labels(&self, connector: bool) -> &BTreeSet<String> {
        if !connector && let Some(secondary) = &self.secondary {
            &secondary.all
        } else {
            &self.paths
        }
    }

    #[cfg(target_os = "linux")]
    fn selected_file<'a>(
        &'a self,
        selector: &str,
        connector: bool,
    ) -> std::io::Result<(&'a std::fs::File, &'a str)> {
        if !connector
            && let Some(secondary) = &self.secondary
            && let Some(selected) = secondary.file(selector)
        {
            return Ok(selected);
        }
        Ok((&self.root, self.exact(selector)?))
    }

    /// Accept these path spellings only as names for the already-issued scope.
    /// The host must resolve configured workspace uniqueness before supplying
    /// this trusted configuration, never forward a request's workspace field.
    #[cfg(target_os = "linux")]
    pub fn with_owned_workspace_spellings(mut self, spellings: [&str; 2]) -> Self {
        self.workspace_selectors = workspace_selector::OwnerWorkspaceSelectors::new(spellings);
        self
    }

    #[cfg(target_os = "linux")]
    fn admit_workspace<'a>(
        &self,
        requested: &'a serde_json::Map<String, Value>,
    ) -> Option<std::borrow::Cow<'a, serde_json::Map<String, Value>>> {
        self.workspace_selectors.admit(&self.alias, requested)
    }

    pub fn alias(&self) -> &str {
        &self.alias
    }
    pub fn paths(&self) -> &BTreeSet<String> {
        &self.paths
    }
    #[cfg(target_os = "linux")]
    fn exact<'a>(&'a self, requested: &str) -> std::io::Result<&'a str> {
        self.paths
            .get(requested)
            .map(String::as_str)
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::PermissionDenied, REFUSED))
    }
    #[cfg(target_os = "linux")]
    pub fn read(&self, path: &str) -> std::io::Result<Vec<u8>> {
        linux::read(&self.root, self.exact(path)?)
    }
    #[cfg(target_os = "linux")]
    pub fn read_bounded(&self, path: &str, max: u64) -> std::io::Result<Vec<u8>> {
        linux::read_bounded(&self.root, self.exact(path)?, max)
    }
    #[cfg(target_os = "linux")]
    pub fn stable_manifest_length(&self, path: &str) -> std::io::Result<u64> {
        linux::stable_manifest_length(&self.root, self.exact(path)?)
    }
    #[cfg(target_os = "linux")]
    pub fn with_stable_read<T>(
        &self,
        path: &str,
        limit: u64,
        consume: impl FnOnce(&mut dyn std::io::Read, u64) -> std::io::Result<T>,
    ) -> std::io::Result<T> {
        linux::with_stable_read(&self.root, self.exact(path)?, limit, consume)
    }
    /// Released ordinary file form; only the normal product dispatcher should
    /// advertise this contract. A preview still uses its existing tool list.
    #[cfg(target_os = "linux")]
    pub fn tool(&self, connector: bool) -> Value {
        let mut tool = self.file_tool(connector);
        if !connector {
            self.add_stdio_project_skill(&mut tool);
        }
        tool
    }

    /// File-only descriptor for hosts that append connection-bound resource modes
    /// before calling `add_stdio_project_skill` on their final local descriptor.
    #[cfg(target_os = "linux")]
    pub fn file_tool(&self, connector: bool) -> Value {
        let mut tool = crate::handler::tool(connector);
        if !connector
            && self.labels(false).len() == 1
            && self
                .labels(false)
                .first()
                .is_some_and(|p| crate::handler::ordinary(p) || sources::qualified(p).is_some())
            && let Some(description) = tool["description"].as_str()
        {
            tool["description"] = json!(format!(
                "{description} Local stdio can also read up to eight explicit windows from the sole granted text file up to 256 KiB in request order. Repeats are allowed only in ranges-only requests without top-level line endpoints and count against the same limits. Use paths with endLine for a single window, or ranges entries with endLine; an omitted startLine means line 1. Do not mix forms unless paths names the sole granted file and ranges contains exactly one window for that same file, with either no top-level line endpoints or a top-level range describing the same bounded window (an omitted startLine means line 1). Set guidanceMode:none or guidanceMode:compact, and maxBytes of at least 1000 per window. Compact adds advisory text only. Requests allow at most 16384 requested bytes and 256 requested lines across the request. No whole-file fallback."
            ));
        }
        if !connector
            && self.secondary.is_some()
            && let Some(description) = tool["description"].as_str()
        {
            tool["description"] = json!(format!(
                "{description} Use source:N/relative/path for exact files individually granted from configured secondary source folders. These files are read-only; no secondary enumeration, skills or resources."
            ));
        }
        if !connector
            && self.directories.is_some()
            && let Some(description) = tool["description"].as_str()
        {
            tool["description"] = json!(format!(
                "{description} A separately granted exact directory also supports live text-file listing under its scoped collection policy. Listing does not grant descendant content access."
            ));
        }
        tool
    }

    /// Applies only to a host-selected local stdio grant. Does not open files.
    #[cfg(target_os = "linux")]
    pub fn add_stdio_project_skill(&self, tool: &mut Value) {
        if tool["name"] == NAME
            && eligible_resource_alias(&self.alias)
            && project_skill::available(&self.paths)
        {
            project_skill::advertise(tool);
        }
    }

    /// Keep the grant's pinned root and raw bytes private even for a canonical
    /// product route. No directory, direct path or task authority is added.
    #[cfg(target_os = "linux")]
    pub fn call(
        &self,
        args: &serde_json::Map<String, Value>,
        connector: bool,
    ) -> Result<Value, &'static str> {
        if args.contains_key("skill") {
            if connector || !eligible_resource_alias(&self.alias) {
                return Err("Project skill unavailable.");
            }
            let args = self
                .admit_workspace(args)
                .ok_or("Project skill unavailable.")?;
            return project_skill::call(&args, &self.alias, &self.paths, |path, max| {
                self.read_bounded(path, max as u64).ok()
            })
            .ok_or("Project skill unavailable.");
        }
        self.call_files(args, connector)
    }

    /// Only the ordinary file/directory/ranges path. A transport that independently
    /// admits named skills calls `call` only after the appropriate envelope check.
    #[cfg(target_os = "linux")]
    pub fn call_files(
        &self,
        args: &serde_json::Map<String, Value>,
        connector: bool,
    ) -> Result<Value, &'static str> {
        let args = self.admit_workspace(args).ok_or(REFUSED)?;
        let mut budget = directory_walk::Budget::default();
        let dirs = self.directories.as_ref().filter(|_| !connector);
        let ordinary = crate::handler::call_with_directories(
            &args,
            &self.alias,
            self.labels(connector),
            connector,
            |path| {
                let (root, relative) = self.selected_file(path, connector).map_err(|_| REFUSED)?;
                linux::read(root, relative).map_err(|_| REFUSED)
            },
            dirs.map(|grant| &grant.paths),
            |path, limit| {
                dirs.ok_or(REFUSED)?
                    .list(&self.root, path, limit, &mut budget)
            },
        )?;
        if !connector
            && ordinary["isError"] == true
            && ordinary["structuredContent"]["skipped"][0]["reason"] == "unavailable"
            && let Some(result) = crate::handler::capped_ranges(
                &args,
                &self.alias,
                self.labels(false),
                |path, windows| {
                    let (root, relative) = self.selected_file(path, false).ok()?;
                    linux::with_stable_read(
                        root,
                        relative,
                        crate::handler::MAX_CAPPED_RANGE_FILE_BYTES,
                        |reader, len| {
                            crate::large_range_scan::scan_many(reader, len, windows)
                                .map_err(std::io::Error::other)
                        },
                    )
                    .ok()
                },
            )
        {
            return Ok(result);
        }
        Ok(ordinary)
    }
}
