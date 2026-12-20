//! Canonical text Search over a server-admitted set of workspace sources.
//!
//! The existing `search` module is deliberately exact-grant oriented.  This
//! module is the larger action boundary used by the native owner: the owner
//! admits the principal and pins the source roots, then supplies a
//! `SearchBackend` which can enumerate and descriptor-read those roots.  The
//! request never supplies a root, source descriptor, or capability.  In
//! particular, a backend must reject a path that is not in its already pinned
//! profile.
//!
//! Keeping the search planner here is important.  A native caller must not
//! run the old JavaScript grep/context pipeline and merely copy its result
//! into Rust.  The same bounded text, glob, regular-expression, batch, and
//! context decisions are made after the authenticated native boundary.

mod source_regex;

use crate::installed_action_protocol::EffectChannel;
use regex::RegexBuilder;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{Duration, Instant},
};
#[cfg(target_os = "linux")]
use std::{
    ffi::CString,
    fs::{self, File},
    io::{self, Read},
    os::fd::{AsRawFd, FromRawFd},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
    process::Command,
};

pub const ACTION: &str = "search.text";
pub const REFUSED: &str = "Search denied or fixed Search arguments are invalid.";
pub const BACKEND_UNAVAILABLE: &str = "Search source is unavailable.";
const DEFAULT_MAX_RESULTS: usize = 200;
const MAX_RESULTS: usize = 1000;
const MAX_QUERY_ITEMS: usize = 8;
const MAX_TERM_UTF16: usize = 1000;
const MAX_GLOB_BYTES: usize = 256;
const MAX_FILES: usize = 50_000;
const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_LINE_UTF16: usize = 400;
const SEARCH_TIMEOUT: Duration = Duration::from_secs(25);
const DEFAULT_CONTEXT_LINES: usize = 3;
const DEFAULT_CONTEXT_BYTES: usize = 128 * 1024;
const DEFAULT_MAX_FILES: usize = 20;
const DEFAULT_MAX_RANGES_PER_FILE: usize = 20;
const DEFAULT_MAX_RANGE_LINES: usize = 200;
const MAX_CONTEXT_BYTES: usize = 384 * 1024;
const MAX_GRAPH_PATHS: usize = 100;

/// A source is an owner-created label, not a request-controlled path.  The
/// primary source has an empty prefix; later configured sources use the
/// public `source:N` spelling.  The fields stay private so a caller cannot
/// mutate the source identity after a scope has been admitted.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SearchSource {
    id: String,
    prefix: String,
}

impl SearchSource {
    pub fn primary(id: impl Into<String>) -> Result<Self, &'static str> {
        Self::new(id.into(), String::new())
    }

    pub fn secondary(number: usize, id: impl Into<String>) -> Result<Self, &'static str> {
        if !(2..=1000).contains(&number) {
            return Err(REFUSED);
        }
        Self::new(id.into(), format!("source:{number}"))
    }

    pub fn new(id: String, prefix: String) -> Result<Self, &'static str> {
        if id.is_empty() || id.len() > 512 || id.chars().any(|c| c.is_control()) {
            return Err(REFUSED);
        }
        if prefix.is_empty() {
            return Ok(Self { id, prefix });
        }
        let Some(number) = prefix.strip_prefix("source:") else {
            return Err(REFUSED);
        };
        if number
            .parse::<usize>()
            .ok()
            .filter(|n| (2..=1000).contains(n))
            .is_none()
        {
            return Err(REFUSED);
        }
        Ok(Self { id, prefix })
    }

    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn prefix(&self) -> &str {
        &self.prefix
    }
}

/// The native owner constructs this only after principal, workspace, direct
/// filesystem, and live Work checks.  `root` is an opaque owner token used to
/// make sure a direct-filesystem request cannot substitute another root.
#[derive(Clone, Debug)]
pub struct SearchScope {
    workspace: String,
    root: Option<String>,
    sources: Vec<SearchSource>,
}

/// Trusted, cache-derived context supplied by the native owner.  The cache
/// itself remains outside this action boundary: the owner may reuse its
/// existing repository-intelligence reader and pass only bounded scores for
/// paths that were already admitted by the Search backend.  A score is a
/// ranking hint, never a path grant, and `call_with_context` only consults it
/// for groups found by the backend.
#[derive(Clone, Debug, Default)]
pub struct SearchContext {
    graph_path_scores: BTreeMap<String, f64>,
    evidence: BTreeMap<String, u8>,
    reads: BTreeMap<String, Vec<(String, usize, usize)>>,
}

/// A bounded receipt from the owner of the persisted repository graph.  The
/// receipt is ranking metadata only: it cannot grant a path, and the Search
/// backend still decides which files are admitted and opens their bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SearchGraphFreshness {
    Current,
}

#[derive(Clone, Debug)]
pub struct SearchGraphReceipt {
    workspace: String,
    generation: u64,
    freshness: SearchGraphFreshness,
    path_scores: BTreeMap<String, f64>,
}

impl SearchGraphReceipt {
    /// Validate the owner-observed cache status before any graph hint is used.
    /// The request cannot supply this receipt; the installed owner must derive
    /// it from its current profile/status and pass only bounded score labels.
    pub fn from_owner_cache(
        workspace: impl Into<String>,
        generation: u64,
        freshness: &str,
        path_scores: BTreeMap<String, f64>,
    ) -> Result<Self, &'static str> {
        let workspace = workspace.into();
        if !valid_workspace_alias(&workspace) || generation == 0 || freshness != "current" {
            return Err(REFUSED);
        }
        let context = Self::validated_scores(path_scores)?;
        Ok(Self {
            workspace,
            generation,
            freshness: SearchGraphFreshness::Current,
            path_scores: context.graph_path_scores,
        })
    }

    fn validated_scores(scores: BTreeMap<String, f64>) -> Result<SearchContext, &'static str> {
        SearchContext::current_graph(scores)
    }
}

impl SearchContext {
    pub fn empty() -> Self {
        Self::default()
    }

    /// Construct current graph guidance from an owner-owned cache receipt.
    /// Scores use the same bounded range as the existing Search projection.
    /// Zero scores are omitted, matching the cache's positive-score filter.
    pub fn current_graph(scores: BTreeMap<String, f64>) -> Result<Self, &'static str> {
        if scores.len() > MAX_GRAPH_PATHS {
            return Err(REFUSED);
        }
        let mut graph_path_scores = BTreeMap::new();
        for (path, score) in scores {
            if !scope_path_label(&path) || !score.is_finite() || !(0.0..=500.0).contains(&score) {
                return Err(REFUSED);
            }
            if score > 0.0 {
                graph_path_scores.insert(path, score);
            }
        }
        Ok(Self {
            graph_path_scores,
            ..Self::default()
        })
    }

    /// Bind a current graph receipt to this exact configured scope. Direct
    /// filesystem scopes are intentionally not eligible for persisted graph
    /// hints, and aliases must match independently of request arguments.
    pub fn from_current_graph(
        scope: &SearchScope,
        receipt: SearchGraphReceipt,
    ) -> Result<Self, &'static str> {
        if scope.root.is_some()
            || scope.workspace != receipt.workspace
            || receipt.generation == 0
            || receipt.freshness != SearchGraphFreshness::Current
        {
            return Err(REFUSED);
        }
        Ok(Self {
            graph_path_scores: receipt.path_scores,
            ..Self::default()
        })
    }

    fn graph_score(&self, path: &str) -> Option<f64> {
        self.graph_path_scores.get(path).copied()
    }
}

impl SearchScope {
    pub fn configured(workspace: String, sources: Vec<SearchSource>) -> Result<Self, &'static str> {
        Self::new(workspace, None, sources)
    }

    pub fn direct(root: String, sources: Vec<SearchSource>) -> Result<Self, &'static str> {
        if root.is_empty() || root.chars().any(|c| c.is_control()) {
            return Err(REFUSED);
        }
        Self::new("@filesystem".into(), Some(root), sources)
    }

    pub fn new(
        workspace: String,
        root: Option<String>,
        sources: Vec<SearchSource>,
    ) -> Result<Self, &'static str> {
        if workspace.is_empty()
            || workspace.len() > 200
            || workspace
                .chars()
                .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'))
            || sources.is_empty()
            || sources.len() > 100
            || sources.first().is_none_or(|s| !s.prefix.is_empty())
            || sources
                .iter()
                .skip(1)
                .enumerate()
                .any(|(i, s)| s.prefix != format!("source:{}", i + 2))
        {
            return Err(REFUSED);
        }
        if (workspace == "@filesystem") != root.is_some()
            || root.as_ref().is_some_and(|r| {
                !Path::new(r).is_absolute() || sources.len() != 1 || r.chars().any(char::is_control)
            })
        {
            return Err(REFUSED);
        }
        Ok(Self {
            workspace,
            root,
            sources,
        })
    }

    pub fn workspace(&self) -> &str {
        &self.workspace
    }
    pub fn sources(&self) -> &[SearchSource] {
        &self.sources
    }
}

/// The production implementation is expected to hold a pinned directory
/// descriptor per source and to revalidate the descriptor immediately before
/// reading.  Returning `Err` from `read_file` is a skipped/unavailable file,
/// not permission to open a request-selected absolute path.
pub trait SearchBackend: Send {
    /// Parallel queries may share only a previously admitted, immutable set
    /// of sources. No worker sees the host's Work channel or its request.
    fn parallel_reader(&self) -> Option<Self>
    where
        Self: Sized,
    {
        None
    }

    fn git_source(&self, _source: &SearchSource) -> bool {
        false
    }

    fn list_files(
        &mut self,
        source: &SearchSource,
        limit: usize,
    ) -> Result<Vec<String>, &'static str>;
    fn read_file(
        &mut self,
        source: &SearchSource,
        relative_path: &str,
        max_bytes: u64,
    ) -> Result<Vec<u8>, &'static str>;

    /// True only if enumeration itself exhausted a budget. Exclusions alone do not truncate.
    fn listing_partial(&self) -> bool {
        false
    }

    /// Distinguish a bounded coverage skip from an ordinary unavailable file.
    /// Backends must return true only when the admitted regular file is larger
    /// than the action's read budget; security exclusions and races stay false.
    fn file_exceeds_limit(
        &mut self,
        _source: &SearchSource,
        _relative_path: &str,
        _max_bytes: u64,
    ) -> bool {
        false
    }
}

/// A native owner-backed Search implementation.  Each source is pinned once
/// at construction and all later reads are relative to that descriptor.  Git
/// is used only for file admission (`git ls-files --cached --others`); file
/// bytes still come from the pinned descriptor, so Git cannot broaden the
/// authority or make the request choose a host path.
#[cfg(target_os = "linux")]
pub struct LocalSearchBackend {
    sources: Arc<[LocalSource]>,
    deadline: Instant,
    listing_partial: bool,
}

#[cfg(target_os = "linux")]
struct LocalSource {
    source: SearchSource,
    root: File,
    named_root: PathBuf,
    private_labels: Vec<String>,
    includes: Vec<String>,
    policy_bytes: Option<Option<Vec<u8>>>,
    exclusions: Vec<String>,
    git: bool,
}

#[cfg(target_os = "linux")]
impl LocalSearchBackend {
    /// Pin one or more owner-admitted roots.  The source labels must be in the
    /// same order as the eventual `SearchScope`; they are never read from the
    /// public request.  `exclusions` are owner policy patterns, not request
    /// globs.
    pub fn from_roots(
        roots: Vec<(SearchSource, PathBuf, Vec<String>)>,
    ) -> Result<Self, &'static str> {
        Self::from_owner_roots(roots, &[], &[])
    }

    /// Called only with paths and policy derived from the verified profile.
    pub(crate) fn from_owner_roots(
        roots: Vec<(SearchSource, PathBuf, Vec<String>)>,
        includes: &[String],
        private_paths: &[PathBuf],
    ) -> Result<Self, &'static str> {
        let held = roots
            .into_iter()
            .map(|(source, path, exclusions)| {
                let fd = pin_root(&path).map_err(|_| BACKEND_UNAVAILABLE)?;
                Ok((source, path, fd, exclusions))
            })
            .collect::<Result<Vec<_>, &'static str>>()?;
        Self::from_pinned_inputs(held, includes, private_paths)
    }

    pub(crate) fn from_held_sources(
        labels: &[SearchSource],
        roots: &[(&Path, &File)],
        includes: &[String],
        excludes: &[String],
        private: &BTreeSet<PathBuf>,
    ) -> Result<Self, &'static str> {
        if labels.len() != roots.len() {
            return Err(BACKEND_UNAVAILABLE);
        }
        let held = labels
            .iter()
            .zip(roots)
            .map(|(source, (path, fd))| {
                Ok((
                    source.clone(),
                    path.to_path_buf(),
                    fd.try_clone().map_err(|_| BACKEND_UNAVAILABLE)?,
                    excludes.to_vec(),
                ))
            })
            .collect::<Result<Vec<_>, &'static str>>()?;
        let protected = private.iter().cloned().collect::<Vec<_>>();
        Self::from_pinned_inputs(held, includes, &protected)
    }

    fn from_pinned_inputs(
        roots: Vec<(SearchSource, PathBuf, File, Vec<String>)>,
        includes: &[String],
        private_paths: &[PathBuf],
    ) -> Result<Self, &'static str> {
        if roots.is_empty()
            || roots.len() > 100
            || includes.len() > 512
            || includes.iter().any(|p| !scope_path_label(p))
        {
            return Err(BACKEND_UNAVAILABLE);
        }
        let mut seen = BTreeSet::new();
        let deadline = Instant::now() + SEARCH_TIMEOUT;
        let mut sources = Vec::with_capacity(roots.len());
        for (source, root, fd, exclusions) in roots {
            if !seen.insert(source.id().to_owned()) || !root.is_absolute() {
                return Err(BACKEND_UNAVAILABLE);
            }
            if exclusions.len() > 512 || exclusions.iter().any(|p| !valid_owner_exclusion(p)) {
                return Err(BACKEND_UNAVAILABLE);
            }
            if private_paths
                .iter()
                .any(|private| root.starts_with(private))
            {
                return Err(BACKEND_UNAVAILABLE);
            }
            let private_labels = private_paths
                .iter()
                .filter_map(|private| private.strip_prefix(&root).ok())
                .map(|relative| {
                    relative
                        .to_str()
                        .map(str::to_owned)
                        .ok_or(BACKEND_UNAVAILABLE)
                })
                .collect::<Result<Vec<_>, _>>()?;
            let named_root = root;
            let root = fd;
            let git = git_work_tree(&root, deadline)?;
            sources.push(LocalSource {
                source,
                root,
                named_root,
                private_labels,
                includes: includes.to_vec(),
                policy_bytes: None,
                exclusions,
                git,
            });
        }
        Ok(Self {
            sources: Arc::from(sources),
            deadline,
            listing_partial: false,
        })
    }

    /// Observe collection policy only after Go and retain its exact bytes or
    /// absence. A policy change during this effect prevents publication.
    pub(crate) fn admit_collection_policy(&mut self) -> Result<(), &'static str> {
        for source in Arc::get_mut(&mut self.sources).ok_or(BACKEND_UNAVAILABLE)? {
            let bytes = source.read_ignore()?;
            if let Some(bytes) = &bytes {
                let text = std::str::from_utf8(bytes).map_err(|_| BACKEND_UNAVAILABLE)?;
                for line in text.lines() {
                    let pattern = line.split('#').next().unwrap_or("").trim();
                    let pattern = pattern
                        .strip_prefix("./")
                        .unwrap_or(pattern)
                        .trim_end_matches('/');
                    if pattern.is_empty() {
                        continue;
                    }
                    if !valid_owner_exclusion(pattern.trim_start_matches('/')) {
                        return Err(BACKEND_UNAVAILABLE);
                    }
                    source.exclusions.push(pattern.to_owned());
                }
                if source.exclusions.len() > 512 {
                    return Err(BACKEND_UNAVAILABLE);
                }
            }
            source.policy_bytes = Some(bytes);
        }
        self.verify_sources()
    }

    /// Convenience for the usual single-workspace owner profile.
    pub fn from_root(
        source: SearchSource,
        root: impl Into<PathBuf>,
        exclusions: Vec<String>,
    ) -> Result<Self, &'static str> {
        Self::from_roots(vec![(source, root.into(), exclusions)])
    }

    pub fn configured_scope(
        &self,
        workspace: impl Into<String>,
    ) -> Result<SearchScope, &'static str> {
        SearchScope::configured(
            workspace.into(),
            self.sources.iter().map(|s| s.source.clone()).collect(),
        )
    }

    pub fn direct_scope(&self, root: impl Into<String>) -> Result<SearchScope, &'static str> {
        SearchScope::direct(
            root.into(),
            self.sources.iter().map(|s| s.source.clone()).collect(),
        )
    }

    pub fn source_labels(&self) -> Vec<SearchSource> {
        self.sources.iter().map(|s| s.source.clone()).collect()
    }

    pub(crate) fn verify_sources(&self) -> Result<(), &'static str> {
        for source in self.sources.iter() {
            source.verify()?;
        }
        Ok(())
    }

    fn source(&self, requested: &SearchSource) -> Result<&LocalSource, &'static str> {
        let source = self
            .sources
            .iter()
            .find(|entry| &entry.source == requested)
            .ok_or(BACKEND_UNAVAILABLE)?;
        source.verify()?;
        Ok(source)
    }
}

#[cfg(target_os = "linux")]
impl LocalSource {
    fn verify(&self) -> Result<(), &'static str> {
        let named = pin_root(&self.named_root).map_err(|_| BACKEND_UNAVAILABLE)?;
        let held = self.root.metadata().map_err(|_| BACKEND_UNAVAILABLE)?;
        let current = named.metadata().map_err(|_| BACKEND_UNAVAILABLE)?;
        if !held.is_dir()
            || !current.is_dir()
            || (held.dev(), held.ino()) != (current.dev(), current.ino())
        {
            return Err(BACKEND_UNAVAILABLE);
        }
        if let Some(expected) = &self.policy_bytes {
            if &self.read_ignore()? != expected {
                return Err(BACKEND_UNAVAILABLE);
            }
        }
        Ok(())
    }

    fn read_ignore(&self) -> Result<Option<Vec<u8>>, &'static str> {
        match open_at(
            self.root.as_raw_fd(),
            b".relaiignore",
            libc::O_PATH | libc::O_CLOEXEC,
            RESOLVE_NO_XDEV | RESOLVE_NO_SYMLINKS | RESOLVE_BENEATH,
        ) {
            Err(error) if error.raw_os_error() == Some(libc::ENOENT) => Ok(None),
            Err(_) => Err(BACKEND_UNAVAILABLE),
            Ok(_) => stable_read(&self.root, ".relaiignore", 64 * 1024)
                .map(Some)
                .map_err(|_| BACKEND_UNAVAILABLE),
        }
    }

    fn permits(&self, path: &str) -> bool {
        relai_read_action::ordinary_navigation_label(path)
            && !self
                .private_labels
                .iter()
                .any(|p| path == p || path.starts_with(&format!("{p}/")))
            && (self.includes.is_empty()
                || self.includes.iter().any(|p| {
                    path == p
                        || path.starts_with(&format!("{p}/"))
                        || p.starts_with(&format!("{path}/"))
                }))
            && !self
                .exclusions
                .iter()
                .any(|pattern| exclusion_matches(pattern, path))
    }
}

#[cfg(target_os = "linux")]
impl SearchBackend for LocalSearchBackend {
    fn parallel_reader(&self) -> Option<Self> {
        Some(Self {
            sources: Arc::clone(&self.sources),
            deadline: self.deadline,
            listing_partial: false,
        })
    }

    fn git_source(&self, source: &SearchSource) -> bool {
        self.sources.iter().any(|s| s.source == *source && s.git)
    }

    fn list_files(
        &mut self,
        source: &SearchSource,
        limit: usize,
    ) -> Result<Vec<String>, &'static str> {
        if !(1..=MAX_FILES).contains(&limit) {
            return Err(BACKEND_UNAVAILABLE);
        }
        let entry = self.source(source)?;
        let Listing {
            files: mut paths,
            partial,
        } = if entry.git {
            git_paths(entry, self.deadline)?
        } else {
            walk_paths(entry, self.deadline, MAX_FILES)
        };
        paths.retain(|path| {
            scope_path(source, path)
                && entry.permits(path)
                && !default_excluded(path)
                && !is_blocked_path(path)
                && !entry
                    .exclusions
                    .iter()
                    .any(|pattern| exclusion_matches(pattern, path))
        });
        paths.sort();
        paths.dedup();
        let partial = partial || paths.len() > limit;
        paths.truncate(limit);
        entry.verify()?;
        self.listing_partial = partial;
        Ok(paths)
    }

    fn listing_partial(&self) -> bool {
        self.listing_partial
    }

    fn read_file(
        &mut self,
        source: &SearchSource,
        relative_path: &str,
        max_bytes: u64,
    ) -> Result<Vec<u8>, &'static str> {
        if !scope_path(source, relative_path) || is_blocked_path(relative_path) || max_bytes == 0 {
            return Err(BACKEND_UNAVAILABLE);
        }
        let entry = self.source(source)?;
        if !entry.permits(relative_path) {
            return Err(BACKEND_UNAVAILABLE);
        }
        let bytes =
            stable_read(&entry.root, relative_path, max_bytes).map_err(|_| BACKEND_UNAVAILABLE)?;
        entry.verify()?;
        Ok(bytes)
    }

    fn file_exceeds_limit(
        &mut self,
        source: &SearchSource,
        relative_path: &str,
        max_bytes: u64,
    ) -> bool {
        let Ok(entry) = self.source(source) else {
            return false;
        };
        entry.permits(relative_path) && oversized_file(&entry.root, relative_path, max_bytes)
    }
}

fn valid_owner_exclusion(pattern: &str) -> bool {
    !pattern.is_empty()
        && pattern.len() <= MAX_GLOB_BYTES
        && !pattern.starts_with('/')
        && !pattern.contains('\\')
        && !pattern.chars().any(char::is_control)
        && !pattern
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
}

fn exclusion_matches(pattern: &str, path: &str) -> bool {
    let anchored = pattern.starts_with('/');
    let clean = pattern.trim_start_matches('/').trim_end_matches('/');
    if !clean.contains('*') {
        return path == clean
            || path.starts_with(&format!("{clean}/"))
            || (!anchored
                && (path.contains(&format!("/{clean}/")) || path.ends_with(&format!("/{clean}"))));
    }
    let expression = clean
        .split('*')
        .map(regex::escape)
        .collect::<Vec<_>>()
        .join(".*");
    let expression = format!(
        "{}{}(?:/|$)",
        if anchored { "^" } else { "(?:^|/)" },
        expression
    );
    regex::Regex::new(&expression).is_ok_and(|r| r.is_match(path))
}

#[cfg(target_os = "linux")]
#[repr(C)]
struct OpenHow {
    flags: u64,
    mode: u64,
    resolve: u64,
}

#[cfg(target_os = "linux")]
const RESOLVE_NO_XDEV: u64 = 0x01;
#[cfg(target_os = "linux")]
const RESOLVE_NO_SYMLINKS: u64 = 0x04;
#[cfg(target_os = "linux")]
const RESOLVE_BENEATH: u64 = 0x08;

#[cfg(target_os = "linux")]
fn open_at(root: libc::c_int, path: &[u8], flags: libc::c_int, resolve: u64) -> io::Result<File> {
    let path = CString::new(path)?;
    let how = OpenHow {
        flags: flags as u64,
        mode: 0,
        resolve,
    };
    // openat2 is deliberately required.  Falling back to path-based opening
    // would reintroduce a symlink/race boundary below the owner grant.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            root,
            path.as_ptr(),
            &how,
            std::mem::size_of::<OpenHow>(),
        )
    };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { File::from_raw_fd(fd as libc::c_int) })
    }
}

#[cfg(target_os = "linux")]
fn pin_root(root: &Path) -> io::Result<File> {
    open_at(
        libc::AT_FDCWD,
        root.as_os_str().as_bytes(),
        libc::O_PATH | libc::O_CLOEXEC | libc::O_DIRECTORY,
        RESOLVE_NO_SYMLINKS,
    )
}

#[cfg(target_os = "linux")]
fn stable_stamp(metadata: &fs::Metadata) -> (u64, u64, u64, u64, i64, i64, i64, i64) {
    (
        metadata.dev(),
        metadata.ino(),
        metadata.nlink(),
        metadata.len(),
        metadata.mtime(),
        metadata.mtime_nsec(),
        metadata.ctime(),
        metadata.ctime_nsec(),
    )
}

#[cfg(target_os = "linux")]
fn stable_read(root: &File, path: &str, max_bytes: u64) -> io::Result<Vec<u8>> {
    let max_bytes = max_bytes.min(MAX_FILE_BYTES);
    let descriptor = open_at(
        root.as_raw_fd(),
        path.as_bytes(),
        libc::O_PATH | libc::O_CLOEXEC,
        RESOLVE_NO_XDEV | RESOLVE_NO_SYMLINKS | RESOLVE_BENEATH,
    )?;
    let before = descriptor.metadata()?;
    if !before.is_file() || before.nlink() != 1 || before.len() > max_bytes {
        return Err(io::Error::other("unstable or oversized file"));
    }
    let file = File::open(format!("/proc/self/fd/{}", descriptor.as_raw_fd()))?;
    if stable_stamp(&before) != stable_stamp(&file.metadata()?) {
        return Err(io::Error::other("file changed during admission"));
    }
    let mut bytes = Vec::with_capacity(before.len() as usize);
    (&file).take(max_bytes + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != before.len()
        || stable_stamp(&before) != stable_stamp(&file.metadata()?)
    {
        return Err(io::Error::other("file changed during read"));
    }
    let named = open_at(
        root.as_raw_fd(),
        path.as_bytes(),
        libc::O_PATH | libc::O_CLOEXEC,
        RESOLVE_NO_XDEV | RESOLVE_NO_SYMLINKS | RESOLVE_BENEATH,
    )?;
    if stable_stamp(&before) != stable_stamp(&named.metadata()?) {
        return Err(io::Error::other("file replaced during read"));
    }
    Ok(bytes)
}

#[cfg(target_os = "linux")]
fn oversized_file(root: &File, path: &str, max_bytes: u64) -> bool {
    let Ok(descriptor) = open_at(
        root.as_raw_fd(),
        path.as_bytes(),
        libc::O_PATH | libc::O_CLOEXEC,
        RESOLVE_NO_XDEV | RESOLVE_NO_SYMLINKS | RESOLVE_BENEATH,
    ) else {
        return false;
    };
    descriptor
        .metadata()
        .map(|metadata| metadata.is_file() && metadata.nlink() == 1 && metadata.len() > max_bytes)
        .unwrap_or(false)
}

#[cfg(target_os = "linux")]
fn root_proc_path(root: &File) -> String {
    format!("/proc/self/fd/{}", root.as_raw_fd())
}

#[cfg(target_os = "linux")]
fn root_command_path(root: &File) -> PathBuf {
    PathBuf::from(root_proc_path(root))
}

// A repository that cannot be inspected must never acquire a wider filesystem
// view. In particular, timeout, a damaged index or config, and oversize output
// are not evidence of a non-repository. These fixed Git operations do not
// receive the query, user options, paths from a frame, or inherited Git config.
const MAX_GIT_STDERR: usize = 64 * 1024;
const MAX_PATH_BYTES: usize = 16 * 1024 * 1024;

fn nonblocking(pipe: &impl AsRawFd) -> io::Result<()> {
    let fd = pipe.as_raw_fd();
    // SAFETY: the child's owned pipe remains open for both fcntl calls.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn drain_pipe(
    pipe: &mut impl Read,
    bytes: &mut Vec<u8>,
    cap: usize,
    eof: &mut bool,
) -> Result<bool, &'static str> {
    if *eof {
        return Ok(false);
    }
    let mut buf = [0u8; 8192];
    match pipe.read(&mut buf) {
        Ok(0) => *eof = true,
        Ok(count) if count <= cap.saturating_sub(bytes.len()) => {
            bytes.extend_from_slice(&buf[..count]);
            return Ok(true);
        }
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) => {}
        _ => return Err(BACKEND_UNAVAILABLE),
    }
    Ok(false)
}

fn git_output(
    root: &File,
    arguments: &[&str],
    deadline: Instant,
    limit: usize,
) -> Result<std::process::Output, &'static str> {
    let mut command = Command::new("/usr/bin/git");
    command
        .current_dir(root_command_path(root))
        .env_clear()
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
        ])
        .args(arguments)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .env("PATH", "/usr/bin:/bin");
    bounded_git_output(command, deadline, limit)
}

// Same bounded two-pipe drain for the private installed Push worktree unit.
// Executable, argv, directory and configuration policy remain caller-specific.
pub(crate) fn bounded_git_output(
    mut command: Command,
    deadline: Instant,
    limit: usize,
) -> Result<std::process::Output, &'static str> {
    use std::process::{Output, Stdio};
    if Instant::now() >= deadline {
        return Err(BACKEND_UNAVAILABLE);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| BACKEND_UNAVAILABLE)?;
    // Each pipe gets one turn per pass, so noisy stderr cannot block stdout
    // or defeat the time budget. There is no waiting reader thread to outlive
    // the effect if the pipe fills or remains open.
    let output = (|| {
        let mut out = child.stdout.take().ok_or(BACKEND_UNAVAILABLE)?;
        let mut err = child.stderr.take().ok_or(BACKEND_UNAVAILABLE)?;
        nonblocking(&out).map_err(|_| BACKEND_UNAVAILABLE)?;
        nonblocking(&err).map_err(|_| BACKEND_UNAVAILABLE)?;
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        let (mut done_out, mut done_err) = (false, false);
        while Instant::now() < deadline {
            let progress = drain_pipe(&mut out, &mut stdout, limit, &mut done_out)?
                | drain_pipe(&mut err, &mut stderr, MAX_GIT_STDERR, &mut done_err)?;
            if done_out
                && done_err
                && let Some(status) = child.try_wait().map_err(|_| BACKEND_UNAVAILABLE)?
            {
                return Ok(Output {
                    status,
                    stdout,
                    stderr,
                });
            }
            if !progress {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        Err(BACKEND_UNAVAILABLE)
    })();
    if output.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    output
}

fn git_work_tree(root: &File, deadline: Instant) -> Result<bool, &'static str> {
    let result = git_output(root, &["rev-parse", "--is-inside-work-tree"], deadline, 32)?;
    if result.status.success() && result.stdout == b"true\n" {
        return Ok(true);
    }
    if git_not_repository(&result) {
        return Ok(false);
    }
    Err(BACKEND_UNAVAILABLE)
}

pub(crate) fn git_not_repository(result: &std::process::Output) -> bool {
    result.status.code() == Some(128)
        && result.stdout.is_empty()
        && (result.stderr
            == b"fatal: not a git repository (or any of the parent directories): .git\n"
            || (result
                .stderr
                .starts_with(b"fatal: not a git repository (or any parent up to mount point ")
                && result.stderr.ends_with(
                    b"Stopping at filesystem boundary (GIT_DISCOVERY_ACROSS_FILESYSTEM not set).\n",
                )))
}

fn git_paths(source: &LocalSource, deadline: Instant) -> Result<Listing, &'static str> {
    let output = git_output(
        &source.root,
        &[
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ],
        deadline,
        MAX_PATH_BYTES,
    )?;
    if !output.status.success() || (!output.stdout.is_empty() && output.stdout.last() != Some(&0)) {
        return Err(BACKEND_UNAVAILABLE);
    }
    let mut listing = Listing::default();
    for (index, raw) in output.stdout.split(|byte| *byte == 0).enumerate() {
        if raw.is_empty() {
            continue;
        }
        if index >= MAX_FILES || Instant::now() >= deadline {
            listing.partial = true;
            break;
        }
        if let Ok(path) = std::str::from_utf8(raw)
            && path.len() <= 4096
            && scope_path(&source.source, path)
        {
            listing.files.push(path.to_owned());
        }
    }
    Ok(listing)
}

#[derive(Default)]
struct Listing {
    files: Vec<String>,
    partial: bool,
}

fn walk_paths(source: &LocalSource, deadline: Instant, entry_budget: usize) -> Listing {
    let mut listing = Listing::default();
    let mut visited = 0usize;
    let mut bytes = 0usize;
    let mut stack = vec![String::new()];
    while let Some(prefix) = stack.pop() {
        if Instant::now() >= deadline {
            listing.partial = true;
            return listing;
        }
        let label = if prefix.is_empty() { "." } else { &prefix };
        let Ok(directory) = open_at(
            source.root.as_raw_fd(),
            label.as_bytes(),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
            RESOLVE_NO_XDEV | RESOLVE_NO_SYMLINKS | RESOLVE_BENEATH,
        ) else {
            continue;
        };
        let Ok(entries) = fs::read_dir(root_proc_path(&directory)) else {
            continue;
        };
        for entry in entries {
            if visited >= entry_budget || Instant::now() >= deadline {
                listing.partial = true;
                return listing;
            }
            visited += 1;
            let Ok(entry) = entry else {
                continue;
            };
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if name == "." || name == ".." {
                continue;
            }
            let path = if prefix.is_empty() {
                name.to_owned()
            } else {
                format!("{prefix}/{name}")
            };
            if path.len() > 4096
                || !source.permits(&path)
                || default_excluded(&path)
                || is_blocked_path(&path)
            {
                continue;
            }
            let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if metadata.file_type().is_symlink() {
                continue;
            }
            bytes += path.len();
            if bytes > MAX_PATH_BYTES {
                listing.partial = true;
                return listing;
            }
            if metadata.is_dir() {
                stack.push(path);
            } else if metadata.is_file() {
                listing.files.push(path);
            }
        }
    }
    listing
}

#[derive(Clone, Debug)]
struct Options {
    fixed: bool,
    ignore_case: bool,
    max_results: usize,
    mode: Mode,
    context_before: usize,
    context_after: usize,
    group_by_file: bool,
    merge_overlaps: bool,
    max_files: usize,
    max_ranges_per_file: usize,
    max_range_lines: usize,
    max_bytes: usize,
    glob: Option<String>,
    explicit: BTreeSet<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Mode {
    Auto,
    Compact,
    Context,
}

#[derive(Clone, Debug)]
struct Match {
    source: usize,
    path: String,
    line: usize,
    text: String,
}

struct Collection {
    matches: Vec<Match>,
    match_count: usize,
    packages: Vec<String>,
    truncated: bool,
    timed_out: bool,
    unavailable_files: usize,
}

/// Execute the complete text Search action against the owner-admitted scope.
/// This is the seam the native service owner should call after it verifies the
/// minted principal and profile.  It intentionally does not accept a path or
/// process callback from the renderer/HTTP request.
pub fn call<B: SearchBackend>(
    backend: &mut B,
    scope: &SearchScope,
    args: &Map<String, Value>,
) -> Result<Value, &'static str> {
    call_with_context(backend, scope, args, &SearchContext::empty())
}

/// Execute Search with optional owner-supplied repository graph guidance.
/// Filesystem admission and reads still come exclusively from `backend`; the
/// context can alter ordering only after a path has produced a match.
pub fn call_with_context<B: SearchBackend>(
    backend: &mut B,
    scope: &SearchScope,
    args: &Map<String, Value>,
    context: &SearchContext,
) -> Result<Value, &'static str> {
    call_with_provider(backend, scope, args, &mut |_, _, _| Ok(context.clone()))
}

/// The shared cache may only rank groups that this action has actually read.
/// No user-supplied hint is accepted; association is by bounded ordinal.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RankingHints {
    masks: Vec<u8>,
    reads: Vec<(usize, String, usize, usize)>,
    scores: Vec<(usize, f64)>,
    freshness: Option<String>,
    generation: Option<u64>,
}

fn decode_hints(
    value: Value,
    scope: &SearchScope,
    labels: &[String],
    work: bool,
    graph: bool,
) -> Result<SearchContext, &'static str> {
    const BAD: &str = "NATIVE_SEARCH_HINTS_UNAVAILABLE";
    let RankingHints {
        masks,
        reads,
        scores,
        freshness,
        generation,
    } = serde_json::from_value(value).map_err(|_| BAD)?;
    if masks.len() != labels.len()
        || masks.iter().any(|mask| *mask > 7)
        || (!work && (masks.iter().any(|m| *m > 0) || !reads.is_empty()))
        || reads.len() > 256
        || scores.len() > MAX_GRAPH_PATHS
    {
        return Err(BAD);
    }
    let mut context = if scores.is_empty() {
        if freshness.is_some() || generation.is_some() {
            return Err(BAD);
        }
        SearchContext::empty()
    } else {
        if !graph || scope.root.is_some() || scope.sources.len() != 1 {
            return Err(BAD);
        }
        let mut ranked = BTreeMap::new();
        for (i, score) in scores {
            if i >= MAX_GRAPH_PATHS
                || score <= 0.0
                || ranked
                    .insert(labels.get(i).ok_or(BAD)?.clone(), score)
                    .is_some()
            {
                return Err(BAD);
            }
        }
        let receipt = SearchGraphReceipt::from_owner_cache(
            scope.workspace(),
            generation.ok_or(BAD)?,
            freshness.as_deref().ok_or(BAD)?,
            ranked,
        )
        .map_err(|_| BAD)?;
        SearchContext::from_current_graph(scope, receipt).map_err(|_| BAD)?
    };
    context.evidence = labels.iter().cloned().zip(masks).collect();
    for (i, sha, start, end) in reads {
        if sha.len() != 64
            || !sha
                .bytes()
                .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
            || start == 0
            || end < start
        {
            return Err(BAD);
        }
        context
            .reads
            .entry(labels.get(i).ok_or(BAD)?.clone())
            .or_default()
            .push((sha, start, end));
    }
    Ok(context)
}

type ContextProvider<'a> =
    dyn FnMut(&[Match], &[String], bool) -> Result<SearchContext, &'static str> + 'a;

pub(crate) fn call_installed<B: SearchBackend>(
    backend: &mut B,
    scope: &SearchScope,
    args: &Map<String, Value>,
    work: bool,
    channel: &mut dyn EffectChannel,
) -> Result<Value, &'static str> {
    let result = call_with_provider(backend, scope, args, &mut |matches, packages, graph| {
        if matches.is_empty() || (!work && !graph) {
            return Ok(SearchContext::empty());
        }
        let mut seen = BTreeSet::new();
        let labels = matches
            .iter()
            .filter_map(|m| seen.insert(m.path.as_str()).then(|| m.path.clone()))
            .collect::<Vec<_>>();
        let packages = if work { packages } else { &[] };
        let hints = channel.search_hints(&labels, packages, graph)?;
        decode_hints(hints, scope, &labels, work, graph)
    });
    // Keep the stock tool-error shape and source number without echoing a
    // caller's pattern or unrelated Git diagnostics through the host.
    let mut body = match result {
        Ok(value) => value,
        Err(source_regex::INVALID_JS) => {
            return Ok(json!({
                "ok":false, "error":"Invalid search pattern: Invalid regular expression."
            }));
        }
        Err(source_regex::INVALID_GIT) => {
            let source = scope
                .sources
                .iter()
                .position(|s| backend.git_source(s))
                .ok_or(BACKEND_UNAVAILABLE)?
                + 1;
            return Ok(json!({
                "ok":false, "error":format!("relai_search failed in source folder {source}: Invalid regular expression.")
            }));
        }
        Err(error) => return Err(error),
    };
    // Internal coverage diagnostics are not part of public Search. Never
    // disclose counts of excluded/unavailable inputs to a caller.
    if let Some(entries) = body.get_mut("results").and_then(Value::as_array_mut) {
        for row in entries {
            row.as_object_mut()
                .ok_or(REFUSED)?
                .remove("unavailableFiles");
        }
    } else {
        body.as_object_mut()
            .ok_or(REFUSED)?
            .remove("unavailableFiles");
    }
    Ok(body)
}

fn call_with_provider<B: SearchBackend>(
    backend: &mut B,
    scope: &SearchScope,
    args: &Map<String, Value>,
    provider: &mut ContextProvider<'_>,
) -> Result<Value, &'static str> {
    validate_call(scope, args)?;
    let terms = query_terms(args)?;
    let options = parse_options(args)?;
    let batched = args.contains_key("queries");
    if !batched {
        let collection = collect_one(backend, scope, &terms[0], &options)?;
        return finish_one(backend, scope, &terms[0], &options, provider, collection);
    }

    let total_results = options.max_results;
    let total_bytes = if args.contains_key("maxBytes") {
        options.max_bytes
    } else {
        MAX_CONTEXT_BYTES
    };
    let started = Instant::now();
    let mut step_time = Duration::ZERO;
    let mut intervals = Vec::with_capacity(terms.len());
    let mut child = options.clone();
    child.max_results = total_results.div_ceil(terms.len()).min(MAX_RESULTS);
    child.max_bytes = total_bytes
        .div_ceil(terms.len())
        .clamp(1000, MAX_CONTEXT_BYTES);
    child.explicit.insert("maxBytes".into());
    if !args.contains_key("mode") {
        child.mode = Mode::Context;
    }
    let mut results = Vec::with_capacity(terms.len());
    let mut remaining_results = total_results;
    let mut remaining_bytes = total_bytes;
    // The stock query plan has width four. Only descriptor-backed collection
    // overlaps; hint exchange and budget publication stay in input order on
    // this same installed owner. All workers join before the next Work check.
    let mut readers = (0..terms.len().min(4))
        .map(|_| backend.parallel_reader())
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default();
    let width = readers.len().max(1);
    for group in terms.chunks(width) {
        let collect = |reader: &mut B, term: &str| {
            let begin = Instant::now();
            collect_one(reader, scope, term, &child).map(|rows| (begin, Instant::now(), rows))
        };
        let collected = if group.len() == 1 {
            vec![collect(backend, &group[0])?]
        } else {
            std::thread::scope(|scope| {
                let mut workers = Vec::with_capacity(group.len());
                for (term, reader) in group.iter().zip(&mut readers) {
                    workers.push(
                        std::thread::Builder::new()
                            .spawn_scoped(scope, move || collect(reader, term))
                            .map_err(|_| BACKEND_UNAVAILABLE)?,
                    );
                }
                workers
                    .into_iter()
                    .map(|worker| worker.join().map_err(|_| BACKEND_UNAVAILABLE)?)
                    .collect::<Result<Vec<_>, _>>()
            })?
        };
        for (term, (begin, end, rows)) in group.iter().zip(collected) {
            intervals.push((begin, end));
            let presenting = Instant::now();
            let mut result = finish_one(backend, scope, term, &child, provider, rows)?;
            trim_result(&mut result, remaining_results, remaining_bytes);
            step_time += end.duration_since(begin) + presenting.elapsed();
            let used_results = result["matches"].as_array().map_or(0, Vec::len);
            let used_bytes = result["returnedBytes"].as_u64().unwrap_or(0) as usize;
            remaining_results = remaining_results.saturating_sub(used_results);
            remaining_bytes = remaining_bytes.saturating_sub(used_bytes);
            results.push(result);
        }
    }
    let wall = started.elapsed();
    let max_concurrent = intervals
        .iter()
        .map(|(at, _)| {
            intervals
                .iter()
                .filter(|(begin, end)| begin <= at && at < end)
                .count()
        })
        .max()
        .unwrap_or(1)
        .max(1);
    let summary = summarize_results(&results);
    Ok(json!({
        "ok": true,
        "workspace": scope.workspace,
        "queries": query_terms(args)?,
        "queryCount": results.len(),
        "execution": {
            "stepCount":results.len(), "completedStepCount":results.len(), "failedStepCount":0,
            "maxConcurrentSteps":max_concurrent, "parallelGroupCount":usize::from(width > 1),
            "overlapTimeMs":step_time.saturating_sub(wall).as_secs_f64()*1000.0,
            "wallTimeMs":wall.as_secs_f64()*1000.0,
            "accumulatedStepTimeMs":step_time.as_secs_f64()*1000.0,
        },
        "maxBytes": total_bytes,
        "results": results.iter().map(compact_batch_result).collect::<Vec<_>>(),
        "matchCount": summary.match_count,
        "resultCount": summary.result_count,
        "returnedBytes": summary.returned_bytes,
        "uniqueFileCount": summary.files,
        "truncated": summary.truncated,
        "next": "Batched search completed in one call. Read only the most relevant returned ranges or refine the smallest query that still needs more evidence."
    }))
}

pub(crate) fn validate_call(
    scope: &SearchScope,
    args: &Map<String, Value>,
) -> Result<(), &'static str> {
    validate_fields(args)?;
    validate_workspace(scope, args)?;
    query_terms(args)?;
    parse_options(args)?;
    if let Some(root) = args.get("root") {
        let requested = root.as_str().ok_or(REFUSED)?;
        if scope.root.as_deref() != Some(requested) {
            return Err(REFUSED);
        }
    } else if scope.root.is_some() {
        return Err(REFUSED);
    }
    Ok(())
}

fn valid_workspace_alias(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 200
        && !value
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'))
}

fn validate_fields(args: &Map<String, Value>) -> Result<(), &'static str> {
    const ALLOWED: &[&str] = &[
        "workspace",
        "root",
        "action",
        "pattern",
        "queries",
        "glob",
        "fixed",
        "ignoreCase",
        "maxResults",
        "maxBytes",
        "mode",
        "contextBefore",
        "contextAfter",
        "groupByFile",
        "mergeOverlaps",
        "maxFiles",
        "maxRangesPerFile",
        "maxRangeLines",
    ];
    if args.keys().any(|key| !ALLOWED.contains(&key.as_str())) {
        return Err(REFUSED);
    }
    if args
        .get("action")
        .is_some_and(|v| v.as_str() != Some("text"))
    {
        return Err(REFUSED);
    }
    Ok(())
}

fn validate_workspace(scope: &SearchScope, args: &Map<String, Value>) -> Result<(), &'static str> {
    if args.get("workspace").and_then(Value::as_str) != Some(scope.workspace()) {
        return Err(REFUSED);
    }
    Ok(())
}

fn query_terms(args: &Map<String, Value>) -> Result<Vec<String>, &'static str> {
    let pattern = args
        .get("pattern")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let queries = args.get("queries");
    if pattern.is_some() && queries.is_some() {
        return Err(REFUSED);
    }
    let values = if let Some(pattern) = pattern {
        vec![pattern]
    } else if let Some(queries) = queries {
        let rows = queries.as_array().ok_or(REFUSED)?;
        if rows.is_empty() || rows.len() > MAX_QUERY_ITEMS {
            return Err(REFUSED);
        }
        rows.iter()
            .map(|row| row.as_str().map(str::to_owned).ok_or(REFUSED))
            .collect::<Result<Vec<_>, _>>()?
    } else {
        return Err(REFUSED);
    };
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(values.len());
    for value in values {
        if value.trim().is_empty()
            || value.encode_utf16().count() > MAX_TERM_UTF16
            || value.contains('\0')
        {
            return Err(REFUSED);
        }
        if seen.insert(value.clone()) {
            out.push(value);
        }
    }
    if out.is_empty() {
        return Err(REFUSED);
    }
    Ok(out)
}

const CONTEXT_OPTIONS: &[&str] = &[
    "contextBefore",
    "contextAfter",
    "groupByFile",
    "mergeOverlaps",
    "maxFiles",
    "maxRangesPerFile",
    "maxRangeLines",
    "maxBytes",
];

impl Options {
    fn apply_auto_tier(&mut self, count: usize) {
        if self.mode != Mode::Auto || count == 0 {
            return;
        }
        let (before, after, files, ranges, lines, bytes) = match count {
            1..=20 => (3, 5, 20, 20, 80, 16 * 1024),
            21..=100 => (3, 5, 10, 8, 80, 16 * 1024),
            _ => (2, 4, 5, 4, 60, 12 * 1024),
        };
        if !self.explicit.contains("contextBefore") {
            self.context_before = before;
        }
        if !self.explicit.contains("contextAfter") {
            self.context_after = after;
        }
        if !self.explicit.contains("maxFiles") {
            self.max_files = files;
        }
        if !self.explicit.contains("maxRangesPerFile") {
            self.max_ranges_per_file = ranges;
        }
        if !self.explicit.contains("maxRangeLines") {
            self.max_range_lines = lines;
        }
        if !self.explicit.contains("maxBytes") {
            self.max_bytes = bytes;
        }
    }
}

pub(crate) fn validate_text_arguments(args: &Map<String, Value>) -> Result<(), &'static str> {
    validate_fields(args)?;
    // The selected dialect depends on each admitted source. Compile only
    // at the bounded effect, never during preflight or Work settlement.
    query_terms(args)?;
    parse_options(args)?;
    Ok(())
}

fn parse_options(args: &Map<String, Value>) -> Result<Options, &'static str> {
    let fixed = args.get("fixed").and_then(Value::as_bool).unwrap_or(false);
    let ignore_case = args
        .get("ignoreCase")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if args.get("fixed").is_some_and(|v| !v.is_boolean())
        || args.get("ignoreCase").is_some_and(|v| !v.is_boolean())
    {
        return Err(REFUSED);
    }
    let max_results = bounded_number(args, "maxResults", 1, MAX_RESULTS, DEFAULT_MAX_RESULTS)?;
    let max_bytes = bounded_number(
        args,
        "maxBytes",
        1000,
        MAX_CONTEXT_BYTES,
        DEFAULT_CONTEXT_BYTES,
    )?;
    let explicit = args.keys().cloned().collect::<BTreeSet<_>>();
    let default_mode = if CONTEXT_OPTIONS.iter().any(|key| args.contains_key(*key)) {
        "context"
    } else {
        "auto"
    };
    let mode = match args
        .get("mode")
        .map(|v| v.as_str().ok_or(REFUSED))
        .transpose()?
        .unwrap_or(default_mode)
    {
        "auto" => Mode::Auto,
        "compact" => Mode::Compact,
        "context" => Mode::Context,
        _ => return Err(REFUSED),
    };
    let context_before = bounded_number(args, "contextBefore", 0, 100, DEFAULT_CONTEXT_LINES)?;
    let context_after = bounded_number(args, "contextAfter", 0, 100, DEFAULT_CONTEXT_LINES)?;
    let max_files = bounded_number(args, "maxFiles", 1, 200, DEFAULT_MAX_FILES)?;
    let max_ranges_per_file = bounded_number(
        args,
        "maxRangesPerFile",
        1,
        100,
        DEFAULT_MAX_RANGES_PER_FILE,
    )?;
    let max_range_lines = bounded_number(args, "maxRangeLines", 1, 1000, DEFAULT_MAX_RANGE_LINES)?;
    let group_by_file = args
        .get("groupByFile")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let merge_overlaps = args
        .get("mergeOverlaps")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if args.get("groupByFile").is_some_and(|v| !v.is_boolean())
        || args.get("mergeOverlaps").is_some_and(|v| !v.is_boolean())
    {
        return Err(REFUSED);
    }
    let glob = args
        .get("glob")
        .map(|v| v.as_str().ok_or(REFUSED))
        .transpose()?
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned);
    if glob
        .as_deref()
        .is_some_and(|v| v.encode_utf16().count() > MAX_GLOB_BYTES || !valid_glob(v))
    {
        return Err(REFUSED);
    }
    Ok(Options {
        explicit,
        fixed,
        ignore_case,
        max_results,
        mode,
        context_before,
        context_after,
        group_by_file,
        merge_overlaps,
        max_files,
        max_ranges_per_file,
        max_range_lines,
        max_bytes,
        glob,
    })
}

fn bounded_number(
    args: &Map<String, Value>,
    key: &str,
    min: usize,
    max: usize,
    fallback: usize,
) -> Result<usize, &'static str> {
    let Some(value) = args.get(key) else {
        return Ok(fallback);
    };
    let number = value.as_f64().ok_or(REFUSED)?;
    if !number.is_finite() {
        return Err(REFUSED);
    }
    Ok(number.floor().clamp(min as f64, max as f64) as usize)
}

fn valid_glob(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('/')
        && !value.contains('\\')
        && !value.contains('\0')
        && !value.split('/').any(|part| part == ".." || part.is_empty())
}

fn collect_one<B: SearchBackend>(
    backend: &mut B,
    scope: &SearchScope,
    term: &str,
    options: &Options,
) -> Result<Collection, &'static str> {
    let started = Instant::now();
    let mut matches = Vec::new();
    let mut match_count = 0usize;
    let mut truncated = false;
    let mut packages = Vec::new();
    let mut unavailable_files = 0usize;
    let mut timed_out = false;
    'sources: for (source_index, source) in scope.sources.iter().enumerate() {
        let git = backend.git_source(source);
        let mut matcher = if options.fixed {
            None
        } else {
            Some(source_regex::SourceRegex::compile(
                term,
                git,
                options.ignore_case,
            )?)
        };
        let glob = options
            .glob
            .as_deref()
            .map(|p| path_matcher(p, git))
            .transpose()?;
        let mut paths = backend
            .list_files(source, MAX_FILES)
            .map_err(|_| BACKEND_UNAVAILABLE)?;
        if backend.listing_partial() || paths.len() >= MAX_FILES {
            truncated = true;
        }
        paths.sort();
        if source_index == 0 && options.mode != Mode::Compact {
            // Reuse the same bounded admitted list: package ranking needs only
            // directory labels, never another walk or JS reads of manifests.
            packages = paths
                .iter()
                .filter_map(|path| {
                    if !scope_path(source, path) || is_blocked_path(path) {
                        return None;
                    }
                    let (dir, file) = path.rsplit_once('/')?;
                    (dir.split('/').count() <= 6
                        && matches!(
                            file,
                            "package.json"
                                | "pubspec.yaml"
                                | "go.mod"
                                | "Cargo.toml"
                                | "pyproject.toml"
                                | "requirements.txt"
                                | "Makefile"
                        ))
                    .then(|| dir.to_owned())
                })
                .take(2000)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
        }
        'files: for path in paths {
            if started.elapsed() >= SEARCH_TIMEOUT {
                timed_out = true;
                truncated = true;
                break 'sources;
            }
            if !eligible_path(&path) || !scope_path(source, &path) || is_blocked_path(&path) {
                continue;
            }
            if glob.as_ref().is_some_and(|g| !g.is_match(&path)) {
                continue;
            }
            let body = match backend.read_file(source, &path, MAX_FILE_BYTES) {
                Ok(body) if body.len() as u64 <= MAX_FILE_BYTES => body,
                _ => {
                    unavailable_files += 1;
                    if backend.file_exceeds_limit(source, &path, MAX_FILE_BYTES) {
                        truncated = true;
                    }
                    continue;
                }
            };
            let Ok(text) = std::str::from_utf8(&body) else {
                unavailable_files += 1;
                continue;
            };
            if body.contains(&0) {
                unavailable_files += 1;
                continue;
            }
            // Git only reports physical lines. The non-Git fallback instead
            // splits the decoded text and includes its final empty element.
            if git && text.is_empty() {
                continue;
            }
            let text = if git {
                text.strip_suffix('\n').unwrap_or(text)
            } else {
                text
            };
            for (index, raw) in text.split('\n').enumerate() {
                let line = raw.strip_suffix('\r').unwrap_or(raw);
                if (index & 255) == 0 && started.elapsed() >= SEARCH_TIMEOUT {
                    truncated = true;
                    timed_out = true;
                    break 'sources;
                }
                let literal = |text: &str, needle: &str| {
                    if options.ignore_case {
                        fold_contains(text, needle)
                    } else {
                        text.contains(needle)
                    }
                };
                let matched = if let Some(regex) = &mut matcher {
                    regex.matches(if git { raw } else { line })?
                } else if git {
                    term.split('\n').any(|part| literal(raw, part))
                } else {
                    literal(line, term)
                };
                if !matched {
                    continue;
                }
                match_count += 1;
                if matches.len() < options.max_results {
                    matches.push(Match {
                        source: source_index,
                        path: qualify(source, &path),
                        line: index + 1,
                        text: clip_utf16(line, MAX_LINE_UTF16),
                    });
                } else {
                    // The stock collector stops this source at the extra
                    // match, but still evaluates later sources and dialects.
                    truncated = true;
                    break 'files;
                }
            }
        }
    }
    if timed_out {
        truncated = true;
    }
    Ok(Collection {
        matches,
        match_count,
        packages,
        truncated,
        timed_out,
        unavailable_files,
    })
}

fn finish_one<B: SearchBackend>(
    backend: &mut B,
    scope: &SearchScope,
    term: &str,
    options: &Options,
    provider: &mut ContextProvider<'_>,
    rows: Collection,
) -> Result<Value, &'static str> {
    let Collection {
        matches,
        match_count,
        packages,
        truncated,
        timed_out,
        unavailable_files,
    } = rows;
    let effective_mode = match options.mode {
        Mode::Compact => Mode::Compact,
        Mode::Context => Mode::Context,
        Mode::Auto if match_count == 0 => Mode::Compact,
        Mode::Auto => Mode::Context,
    };
    let auto_tier = if match_count == 0 {
        Some("empty")
    } else if match_count <= 20 {
        Some("focused")
    } else if match_count <= 100 {
        Some("moderate")
    } else {
        Some("broad")
    };
    let mut out = json!({
        "ok": true, "workspace": scope.workspace, "pattern": term,
        "matches": matches.iter().map(match_json).collect::<Vec<_>>(),
        "matchCount": match_count.max(matches.len()),
        "unavailableFiles":unavailable_files,
        "truncated": truncated,
    });
    if let Some(glob) = &options.glob {
        out["glob"] = json!(glob);
    }
    if options.mode == Mode::Auto {
        out["mode"] = json!("auto");
        out["effectiveMode"] = json!(if effective_mode == Mode::Context {
            "context"
        } else {
            "compact"
        });
        if let Some(tier) = auto_tier {
            out["autoTier"] = json!(tier);
        }
    } else if effective_mode == Mode::Context {
        out["mode"] = json!("context");
    }
    if effective_mode == Mode::Context {
        let graph_eligible = options.mode == Mode::Auto
            && auto_tier != Some("focused")
            && scope.root.is_none()
            && scope.sources.len() == 1;
        let context = provider(&matches, &packages, graph_eligible)?;
        let mut tuned = options.clone();
        tuned.apply_auto_tier(match_count);
        let graph_prioritized = graph_eligible
            && matches
                .iter()
                .any(|item| context.graph_score(&item.path).is_some());
        let context_result = build_context(
            backend,
            scope,
            &matches,
            term,
            &tuned,
            &context,
            graph_prioritized,
        )?;
        for (key, value) in context_result.as_object().ok_or(REFUSED)? {
            out[key] = value.clone();
        }
        if options.mode == Mode::Auto {
            out["selectionStrategy"] = json!(if graph_prioritized {
                "path-match-density-and-graph"
            } else {
                "path-and-match-density"
            });
        }
        out["next"] = json!(if timed_out && !matches.is_empty() {
            "Search reached its time budget and returned partial context. Narrow the pattern or glob if more coverage is needed."
        } else if matches.is_empty() {
            "No matches. Try a shorter pattern, ignoreCase:true, or relai_snapshot for the file list."
        } else if options.mode == Mode::Auto {
            if graph_prioritized {
                "Adaptive context is graph-prioritized using the cached structural index. Use relai_read only when a wider range or complete file is needed."
            } else {
                "Adaptive context is included for prioritized matches. Use relai_read only when a wider range or complete file is needed."
            }
        } else {
            "Context is included. Use relai_read only when a wider range or complete file is needed."
        });
    } else {
        out["next"] = json!(if timed_out && !matches.is_empty() {
            "Search reached its time budget and returned partial results. Narrow the pattern or glob if more coverage is needed."
        } else if !matches.is_empty() {
            "Read only the relevant ranges with relai_read { paths, startLine, endLine }."
        } else {
            "No matches. Try a shorter pattern, ignoreCase:true, or relai_snapshot for the file list."
        });
    }
    Ok(out)
}

fn match_json(item: &Match) -> Value {
    json!({"path":item.path,"line":item.line,"text":item.text})
}

fn qualify(source: &SearchSource, path: &str) -> String {
    if source.prefix.is_empty() {
        path.to_owned()
    } else {
        format!("{}/{path}", source.prefix)
    }
}

fn scope_path(_source: &SearchSource, path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
        && !path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
}

fn scope_path_label(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 4096
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
        && !path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
}

fn eligible_path(path: &str) -> bool {
    path.len() <= 4096
        && !path
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
}

fn is_blocked_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let parts: Vec<_> = lower.split('/').collect();
    if parts.iter().any(|p| {
        matches!(
            *p,
            ".git" | ".ssh" | ".aws" | ".azure" | ".kube" | "secret" | "secrets" | "credentials"
        )
    }) {
        return true;
    }
    let leaf = parts.last().copied().unwrap_or_default();
    if leaf == ".env"
        || (leaf.starts_with(".env.")
            && !matches!(
                leaf,
                ".env.example" | ".env.template" | ".env.sample" | ".env.defaults"
            ))
    {
        return true;
    }
    matches!(
        leaf,
        "id_rsa" | "id_ed25519" | ".npmrc" | ".pypirc" | ".netrc" | "kubeconfig"
    ) || [".pem", ".key", ".p12", ".pfx"]
        .iter()
        .any(|suffix| leaf.ends_with(suffix))
        || leaf.starts_with("secret.")
        || leaf.starts_with("credential.")
}

fn default_excluded(path: &str) -> bool {
    const NAMES: &[&str] = &[
        ".git",
        "node_modules",
        "dist",
        "build",
        "coverage",
        ".next",
        ".nuxt",
        ".svelte-kit",
        ".turbo",
        ".cache",
        ".parcel-cache",
        ".vite",
        ".pytest_cache",
        "__pycache__",
        ".venv",
        "venv",
        "target",
        "bin",
        "obj",
        "DerivedData",
        ".gradle",
        ".idea",
        ".vscode",
        "vendor",
        ".pnpm-store",
        "storybook-static",
        ".nyc_output",
        "htmlcov",
        ".dart_tool",
        ".flutter-plugins",
        ".flutter-plugins-dependencies",
        ".pub-cache",
        ".pub",
        ".mypy_cache",
        ".ruff_cache",
        ".tox",
        ".nox",
        ".hypothesis",
        ".eggs",
        "site-packages",
        ".coverage",
        ".angular",
        ".expo",
        ".serverless",
        ".terraform",
        ".bloop",
        ".metals",
        ".scala-build",
        ".stack-work",
        ".cabal",
        "Pods",
        "Carthage",
        "xcuserdata",
        ".vs",
        "cmake-build-debug",
        "cmake-build-release",
        ".rel-ai-mcp",
        ".rel-ai-mcp-state",
        ".relai",
        ".output",
        "playwright-report",
        "test-results",
        ".playwright",
    ];
    path.split('/').any(|part| NAMES.contains(&part))
}

// Compile once per query and source, never once per path. Git's default
// pathspec can cross separators; the filesystem fallback uses segment globs.
// This is a filter over admitted labels only: no user pattern becomes a Git
// argument, file name, or input to a further directory walk.
fn path_matcher(pattern: &str, git: bool) -> Result<regex::Regex, &'static str> {
    let mut pattern = pattern.strip_prefix("./").unwrap_or(pattern);
    let mut segmented = !git;
    let mut literal = false;
    let mut icase = false;
    if git && let Some(spec) = pattern.strip_prefix(":(") {
        let (magic, rest) = spec.split_once(')').ok_or(REFUSED)?;
        for option in magic.split(',') {
            match option {
                "glob" => segmented = true,
                "literal" => literal = true,
                "icase" => icase = true,
                _ => return Err(REFUSED),
            }
        }
        if (segmented && literal) || !valid_glob(rest) {
            return Err(REFUSED);
        }
        pattern = rest;
    }
    let mut out = String::from(r"\A");
    let chars: Vec<_> = pattern.chars().collect();
    let mut i = 0;
    let mut wildcard = false;
    while i < chars.len() {
        let leading = i == 0 || chars[i - 1] == '/';
        match chars[i] {
            '*' if !literal => {
                wildcard = true;
                let start = i;
                while chars.get(i + 1) == Some(&'*') {
                    i += 1;
                }
                if !segmented {
                    out.push_str(".*");
                } else if i == start + 1 && leading && (i + 1 == chars.len() || chars[i + 1] == '/')
                {
                    if i + 1 == chars.len() {
                        out.push_str(if git {
                            ".*"
                        } else {
                            r"(?:[^/.][^/]*/)*[^/.][^/]*"
                        });
                    } else {
                        out.push_str(if git {
                            r"(?:[^/]+/)*"
                        } else {
                            r"(?:[^/.][^/]*/)*"
                        });
                        i += 1;
                    }
                } else if leading && !git {
                    // A segment beginning in a wildcard does not consume a
                    // dotfile. An explicit leading dot remains matchable.
                    out.push_str(r"(?:[^./][^/]*)?");
                } else {
                    out.push_str("[^/]*");
                }
            }
            '?' if !literal => {
                wildcard = true;
                out.push_str(if !segmented {
                    "."
                } else if leading && !git {
                    "[^/.]"
                } else {
                    "[^/]"
                });
            }
            '[' if !literal
                && let Some(end) = chars[i + 1..].iter().position(|c| *c == ']')
                && end > 0 =>
            {
                wildcard = true;
                let body = &chars[i + 1..i + 1 + end];
                let negate = matches!(body[0], '!' | '^') && body.len() > 1;
                out.push('[');
                if negate {
                    out.push('^');
                    if segmented {
                        out.push('/');
                    }
                }
                for c in &body[usize::from(negate)..] {
                    if *c == '-' {
                        out.push('-');
                    } else {
                        out.push_str(&regex::escape(&c.to_string()));
                    }
                }
                out.push(']');
                i += end + 1;
            }
            c => out.push_str(&regex::escape(&c.to_string())),
        }
        i += 1;
    }
    if git && !wildcard {
        out.push_str("(?:/.*)?");
    }
    out.push_str(r"\z");
    RegexBuilder::new(&out)
        .case_insensitive(icase)
        .dot_matches_new_line(true)
        .size_limit(1024 * 1024)
        .build()
        .map_err(|_| REFUSED)
}

fn fold_contains(line: &str, term: &str) -> bool {
    line.to_lowercase().contains(&term.to_lowercase())
}

fn clip_utf16(value: &str, max_units: usize) -> String {
    let mut units = 0;
    for (byte, c) in value.char_indices() {
        let next = units + c.len_utf16();
        if next > max_units {
            return value[..byte].to_owned();
        }
        units = next;
    }
    value.to_owned()
}

fn build_context<B: SearchBackend>(
    backend: &mut B,
    scope: &SearchScope,
    matches: &[Match],
    term: &str,
    options: &Options,
    context: &SearchContext,
    graph_prioritized: bool,
) -> Result<Value, &'static str> {
    let mut grouped: BTreeMap<(usize, String), Vec<usize>> = BTreeMap::new();
    for item in matches {
        grouped
            .entry((item.source, item.path.clone()))
            .or_default()
            .push(item.line);
    }
    let mut files = Vec::new();
    let mut skipped = Vec::new();
    let mut remaining = options.max_bytes;
    let mut omitted_files = 0usize;
    let mut omitted_ranges = 0usize;
    let mut returned_bytes = 0usize;
    let mut returned_ranges = 0usize;
    let mut context_match_count = 0usize;
    let mut content_truncated = false;
    let mut groups: Vec<_> = grouped.into_iter().collect();
    if options.mode == Mode::Auto && !groups.is_empty() {
        let mut ranking =
            relai_search_ranking_wasm::Ranking::new(term, groups.len()).ok_or(REFUSED)?;
        for ((_, path), lines) in &groups {
            let score = if graph_prioritized {
                context.graph_score(path).unwrap_or_default()
            } else {
                0.0
            };
            let mask = u32::from(*context.evidence.get(path).unwrap_or(&0));
            if !ranking.offer(path, lines.len() as u32, mask, score) {
                return Err(REFUSED);
            }
        }
        let order = ranking.finish().ok_or(REFUSED)?;
        let mut original = groups.into_iter().map(Some).collect::<Vec<_>>();
        groups = order
            .into_iter()
            .map(|index| original[index as usize].take().ok_or(REFUSED))
            .collect::<Result<Vec<_>, _>>()?;
    }

    for (group_index, ((source_index, qualified_path), lines)) in groups.iter().enumerate() {
        if group_index >= options.max_files || remaining == 0 {
            omitted_files += groups.len() - group_index;
            break;
        }
        let source_path = if *source_index == 0 {
            qualified_path.clone()
        } else {
            qualified_path
                .split_once('/')
                .map(|(_, rest)| rest.to_owned())
                .ok_or(REFUSED)?
        };
        let body =
            match backend.read_file(&scope.sources[*source_index], &source_path, MAX_FILE_BYTES) {
                Ok(body) if body.len() as u64 <= MAX_FILE_BYTES => body,
                _ => {
                    skipped.push(json!({"path":qualified_path,"reason":"File unavailable."}));
                    continue;
                }
            };
        if body.contains(&0) {
            skipped.push(json!({"path":qualified_path,"reason":"binary-looking file"}));
            continue;
        }
        let text = std::str::from_utf8(&body).map_err(|_| REFUSED)?;
        let split = split_lines(text);
        let mut unique = BTreeSet::new();
        for line in lines {
            if *line >= 1 && *line <= split.len() {
                unique.insert(*line);
            }
        }
        let sha256 = format!("{:x}", Sha256::digest(&body));
        let mut ranges = build_ranges(&unique, split.len(), options);
        if let Some(previous) = context.reads.get(qualified_path) {
            ranges.retain(|range| {
                !previous.iter().any(|(sha, start, end)| {
                    sha == &sha256 && *start <= range.start_line && *end >= range.end_line
                })
            });
        }
        if ranges.len() > options.max_ranges_per_file {
            omitted_ranges += ranges.len() - options.max_ranges_per_file;
            ranges.truncate(options.max_ranges_per_file);
        }
        let mut returned = Vec::new();
        for (range_index, range) in ranges.iter().enumerate() {
            if remaining == 0 {
                omitted_ranges += ranges.len() - range_index;
                break;
            }
            let fitted = fit_range(&split, range, remaining, &unique);
            let Some(fitted) = fitted else {
                omitted_ranges += ranges.len() - range_index;
                break;
            };
            remaining -= fitted.returned_bytes;
            returned_bytes += fitted.returned_bytes;
            returned_ranges += 1;
            context_match_count += fitted.match_lines.len();
            content_truncated |= fitted.content_truncated;
            let mut row = json!({
                "startLine":fitted.start_line,"endLine":fitted.end_line,"matchLines":fitted.match_lines,
                "content":fitted.content,"returnedBytes":fitted.returned_bytes,
            });
            if fitted.content_truncated {
                row["contentTruncated"] = json!(true);
                row["requestedStartLine"] = json!(fitted.requested_start_line);
                row["requestedEndLine"] = json!(fitted.requested_end_line);
            }
            returned.push(row);
        }
        if returned.is_empty() {
            continue;
        }
        files.push(json!({
            "path":qualified_path,"sha256":sha256,"bytes":body.len(),"lineCount":split.len(),
            "matchCount":unique.len(),"returnedMatchCount":returned.iter().flat_map(|r| r["matchLines"].as_array().into_iter().flatten()).count(),"ranges":returned
        }));
    }
    let result = json!({
        "contextBefore":options.context_before,"contextAfter":options.context_after,"groupByFile":options.group_by_file,
        "mergeOverlaps":options.merge_overlaps,"maxFiles":options.max_files,"maxRangesPerFile":options.max_ranges_per_file,
        "maxRangeLines":options.max_range_lines,"returnedFileCount":files.len(),"returnedRangeCount":returned_ranges,
        "contextMatchCount":context_match_count,"returnedBytes":returned_bytes,"maxBytes":options.max_bytes,
        "omittedFiles":omitted_files,"omittedRanges":omitted_ranges,
        "contextTruncated":omitted_files > 0 || omitted_ranges > 0 || !skipped.is_empty() || content_truncated,
        "files":files
    });
    let mut result = result;
    if !skipped.is_empty() {
        result["contextSkipped"] = json!(skipped);
    }
    if !options.group_by_file {
        let contexts = result["files"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|file| {
                file["ranges"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|range| {
                        let mut row = range.clone();
                        if let Some(object) = row.as_object_mut() {
                            for key in ["path", "sha256", "bytes", "lineCount"] {
                                object.insert(key.into(), file[key].clone());
                            }
                        }
                        row
                    })
            })
            .collect::<Vec<_>>();
        result["contexts"] = json!(contexts);
        result.as_object_mut().ok_or(REFUSED)?.remove("files");
    }
    Ok(result)
}

#[derive(Clone, Debug)]
struct Range {
    start_line: usize,
    end_line: usize,
    match_lines: Vec<usize>,
}
#[derive(Clone, Debug)]
struct Fitted {
    start_line: usize,
    end_line: usize,
    match_lines: Vec<usize>,
    content: String,
    returned_bytes: usize,
    content_truncated: bool,
    requested_start_line: usize,
    requested_end_line: usize,
}

fn build_ranges(lines: &BTreeSet<usize>, line_count: usize, options: &Options) -> Vec<Range> {
    let mut out = Vec::new();
    for line in lines {
        let mut start = line.saturating_sub(options.context_before).max(1);
        let mut end = (*line + options.context_after).min(line_count);
        if end - start + 1 > options.max_range_lines {
            let before = (*line - start).min((options.max_range_lines - 1) / 2);
            start = *line - before;
            end = line_count.min(start + options.max_range_lines - 1);
            start = start
                .min((end + 1).saturating_sub(options.max_range_lines))
                .max(1);
        }
        let current = Range {
            start_line: start,
            end_line: end,
            match_lines: vec![*line],
        };
        let Some(previous) = out.last_mut() else {
            out.push(current);
            continue;
        };
        let merged_end = previous.end_line.max(current.end_line);
        if options.merge_overlaps
            && current.start_line <= previous.end_line + 1
            && merged_end - previous.start_line + 1 <= options.max_range_lines
        {
            previous.end_line = merged_end;
            previous.match_lines.extend(current.match_lines);
            previous.match_lines.sort_unstable();
        } else {
            out.push(current);
        }
    }
    out
}

fn fit_range(
    lines: &[&str],
    range: &Range,
    budget: usize,
    match_set: &BTreeSet<usize>,
) -> Option<Fitted> {
    let requested_start_line = range.start_line;
    let requested_end_line = range.end_line;
    let first_match = *range.match_lines.first()?;
    let last_match = *range.match_lines.last()?;
    let mut start = requested_start_line;
    let mut end = requested_end_line;
    let mut content = join_lines(lines, start, end);
    while content.len() > budget && (start < first_match || end > last_match) {
        let before = first_match - start;
        let after = end - last_match;
        if after >= before && end > last_match {
            end -= 1;
        } else if start < first_match {
            start += 1;
        }
        content = join_lines(lines, start, end);
    }
    if content.len() > budget {
        start = first_match;
        end = first_match;
        content = truncate_utf8(
            lines.get(first_match - 1).copied().unwrap_or_default(),
            budget,
        );
    }
    if content.len() > budget {
        return None;
    }
    let match_lines = range
        .match_lines
        .iter()
        .copied()
        .filter(|line| *line >= start && *line <= end && match_set.contains(line))
        .collect::<Vec<_>>();
    let returned_bytes = content.len();
    Some(Fitted {
        start_line: start,
        end_line: end,
        match_lines,
        content,
        returned_bytes,
        content_truncated: start != requested_start_line
            || end != requested_end_line
            || returned_bytes < join_lines(lines, start, end).len(),
        requested_start_line,
        requested_end_line,
    })
}

fn join_lines(lines: &[&str], start: usize, end: usize) -> String {
    if start == 0 || end < start {
        return String::new();
    }
    lines.get(start - 1..end).unwrap_or_default().join("\n")
}

/// Match the existing public context contract: a terminal separator in a
/// non-empty file adds a line and remains in a range covering the whole file.
fn split_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'\n' || bytes[index] == b'\r' {
            lines.push(&text[start..index]);
            if bytes[index] == b'\r' && bytes.get(index + 1) == Some(&b'\n') {
                index += 1;
            }
            index += 1;
            start = index;
        } else {
            index += 1;
        }
    }
    lines.push(&text[start..]);
    lines
}

fn truncate_utf8(value: &str, budget: usize) -> String {
    if value.len() <= budget {
        return value.to_owned();
    }
    let mut end = budget.min(value.len());
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_owned()
}

/// Keep graph ordering equivalent to the existing bounded Search projection:
/// direct path matches and lexical density remain useful, while a current
/// graph score breaks otherwise similar matches.  The graph score is clamped
/// again at the decision point so a valid owner receipt cannot dominate the
/// deterministic lexical signal with an out-of-range value.
fn compact_batch_result(value: &Value) -> Value {
    let mut out = value.clone();
    if let Some(object) = out.as_object_mut() {
        for key in ["ok", "workspace", "next"] {
            object.remove(key);
        }
    }
    out
}

fn trim_result(value: &mut Value, max_results: usize, max_bytes: usize) {
    let mut trimmed = false;
    if let Some(matches) = value.get_mut("matches").and_then(Value::as_array_mut) {
        if matches.len() > max_results {
            matches.truncate(max_results);
            trimmed = true;
            value["truncated"] = json!(true);
        }
    }
    if trimmed
        || value
            .get("returnedBytes")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize
            > max_bytes
    {
        if let Some(files) = value.get_mut("files").and_then(Value::as_array_mut) {
            files.clear();
        }
        if let Some(contexts) = value.get_mut("contexts").and_then(Value::as_array_mut) {
            contexts.clear();
        }
        value["returnedBytes"] = json!(0);
        value["returnedFileCount"] = json!(0);
        value["returnedRangeCount"] = json!(0);
        value["contextMatchCount"] = json!(0);
        value["contextTruncated"] = json!(true);
    }
}

struct Summary {
    match_count: usize,
    result_count: usize,
    returned_bytes: usize,
    files: usize,
    truncated: bool,
}
fn summarize_results(results: &[Value]) -> Summary {
    let mut files = BTreeSet::new();
    let mut summary = Summary {
        match_count: 0,
        result_count: 0,
        returned_bytes: 0,
        files: 0,
        truncated: false,
    };
    for result in results {
        let matches = result["matches"].as_array().map_or(0, Vec::len);
        let ranked = result["results"].as_array().map_or(0, Vec::len);
        summary.match_count += result["matchCount"]
            .as_u64()
            .unwrap_or((matches.max(ranked)) as u64) as usize;
        summary.result_count += matches.max(ranked);
        summary.returned_bytes += result["returnedBytes"].as_u64().unwrap_or(0) as usize;
        summary.truncated |= result["truncated"] == true || result["contextTruncated"] == true;
        if let Some(rows) = result["matches"].as_array() {
            for row in rows {
                if let Some(path) = row["path"].as_str() {
                    files.insert(path.to_owned());
                }
            }
        }
        if let Some(rows) = result["files"].as_array() {
            for row in rows {
                if let Some(path) = row["path"].as_str() {
                    files.insert(path.to_owned());
                }
            }
        }
    }
    summary.files = files.len();
    summary
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeSet, HashMap};

    struct Memory {
        files: HashMap<(String, String), Vec<u8>>,
    }
    impl SearchBackend for Memory {
        fn list_files(
            &mut self,
            source: &SearchSource,
            limit: usize,
        ) -> Result<Vec<String>, &'static str> {
            Ok(self
                .files
                .keys()
                .filter(|(id, _)| id == source.id())
                .take(limit)
                .map(|(_, path)| path.clone())
                .collect())
        }
        fn read_file(
            &mut self,
            source: &SearchSource,
            path: &str,
            max: u64,
        ) -> Result<Vec<u8>, &'static str> {
            self.files
                .get(&(source.id.clone(), path.into()))
                .cloned()
                .filter(|v| v.len() as u64 <= max)
                .ok_or(BACKEND_UNAVAILABLE)
        }
    }

    struct CoverageMemory {
        files: HashMap<(String, String), Vec<u8>>,
        unavailable: BTreeSet<String>,
        oversized: BTreeSet<String>,
    }

    impl SearchBackend for CoverageMemory {
        fn list_files(
            &mut self,
            source: &SearchSource,
            limit: usize,
        ) -> Result<Vec<String>, &'static str> {
            Ok(self
                .files
                .keys()
                .filter(|(id, _)| id == source.id())
                .take(limit)
                .map(|(_, path)| path.clone())
                .collect())
        }

        fn read_file(
            &mut self,
            source: &SearchSource,
            path: &str,
            max: u64,
        ) -> Result<Vec<u8>, &'static str> {
            if self.unavailable.contains(path) || self.oversized.contains(path) {
                return Err(BACKEND_UNAVAILABLE);
            }
            self.files
                .get(&(source.id.clone(), path.into()))
                .cloned()
                .filter(|v| v.len() as u64 <= max)
                .ok_or(BACKEND_UNAVAILABLE)
        }

        fn file_exceeds_limit(&mut self, _source: &SearchSource, path: &str, _max: u64) -> bool {
            self.oversized.contains(path)
        }
    }

    fn fixture() -> (SearchScope, Memory) {
        let sources = vec![
            SearchSource::primary("primary").unwrap(),
            SearchSource::secondary(2, "secondary").unwrap(),
        ];
        let scope = SearchScope::configured("repo".into(), sources).unwrap();
        let mut files = HashMap::new();
        files.insert(
            ("primary".into(), "src/lib.rs".into()),
            b"one\nNeedle alpha\nthree\n".to_vec(),
        );
        files.insert(
            ("primary".into(), "src/secret.txt".into()),
            b"Needle must not leak\n".to_vec(),
        );
        files.insert(
            ("secondary".into(), "src/lib.rs".into()),
            b"Needle beta\n".to_vec(),
        );
        (scope, Memory { files })
    }

    #[test]
    fn oversized_admitted_file_marks_truncated_but_ordinary_unavailable_does_not() {
        let source = SearchSource::primary("primary").unwrap();
        let scope = SearchScope::configured("repo".into(), vec![source]).unwrap();
        let files = [
            (
                ("primary".into(), "a-large.txt".into()),
                b"needle large\n".to_vec(),
            ),
            (
                ("primary".into(), "b-small.txt".into()),
                b"needle small\n".to_vec(),
            ),
        ]
        .into_iter()
        .collect();
        let mut oversized = CoverageMemory {
            files,
            unavailable: BTreeSet::new(),
            oversized: BTreeSet::from(["a-large.txt".into()]),
        };
        let args = json!({
            "workspace": "repo",
            "pattern": "needle",
            "fixed": true,
            "mode": "compact"
        });
        let out = call(&mut oversized, &scope, args.as_object().unwrap()).unwrap();
        assert_eq!(out["truncated"], true);
        assert_eq!(out["unavailableFiles"], 1);
        assert!(
            out["matches"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["path"] == "b-small.txt")
        );

        let files = [
            (
                ("primary".into(), "a-unreadable.txt".into()),
                b"needle unavailable\n".to_vec(),
            ),
            (
                ("primary".into(), "b-small.txt".into()),
                b"needle ordinary\n".to_vec(),
            ),
        ]
        .into_iter()
        .collect();
        let mut ordinary = CoverageMemory {
            files,
            unavailable: BTreeSet::from(["a-unreadable.txt".into()]),
            oversized: BTreeSet::new(),
        };
        let out = call(&mut ordinary, &scope, args.as_object().unwrap()).unwrap();
        assert_eq!(out["truncated"], false);
        assert_eq!(out["unavailableFiles"], 1);
        assert!(
            out["matches"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["path"] == "b-small.txt")
        );
    }

    #[test]
    fn full_scope_search_spans_sources_and_keeps_secret_paths_out() {
        let (scope, mut memory) = fixture();
        let args = serde_json::from_value::<Value>(
            json!({"workspace":"repo","pattern":"Needle","fixed":true,"mode":"compact"}),
        )
        .unwrap();
        let out = call(&mut memory, &scope, args.as_object().unwrap()).unwrap();
        let matches = out["matches"].as_array().unwrap();
        assert_eq!(matches.len(), 2);
        assert_eq!(matches[0]["path"], "src/lib.rs");
        assert_eq!(matches[1]["path"], "source:2/src/lib.rs");
    }

    #[test]
    fn pathspecs_only_filter_admitted_labels_and_follow_source_semantics() {
        assert!(path_matcher("*.js", true).unwrap().is_match("src/sub/a.js"));
        assert!(
            path_matcher("src/*.js", true)
                .unwrap()
                .is_match("src/sub/a.js")
        );
        assert!(
            !path_matcher("src/*.js", false)
                .unwrap()
                .is_match("src/sub/a.js")
        );
        assert!(
            !path_matcher(":(glob)src/*.js", true)
                .unwrap()
                .is_match("src/sub/a.js")
        );
        assert!(path_matcher("src", true).unwrap().is_match("src/sub/a.js"));
        assert!(!path_matcher("src", false).unwrap().is_match("src/sub/a.js"));
        assert!(
            path_matcher("**/[a-d]?.js", false)
                .unwrap()
                .is_match("src/sub/a2.js")
        );
        assert!(
            path_matcher("**/[!a-d]?.js", false)
                .unwrap()
                .is_match("q1.js")
        );
        assert!(
            !path_matcher("**/*.js", false)
                .unwrap()
                .is_match("src/.hidden/x.js")
        );
        assert!(
            path_matcher(":(icase,literal)src/M[1].js", true)
                .unwrap()
                .is_match("src/m[1].js")
        );
    }

    #[test]
    fn regex_glob_and_context_match_the_user_contract() {
        let (scope, mut memory) = fixture();
        let args = json!({"workspace":"repo","pattern":"needle (alpha|beta)","ignoreCase":true,"glob":"src/*.rs","mode":"context","maxBytes":1000});
        let out = call(&mut memory, &scope, args.as_object().unwrap()).unwrap();
        assert_eq!(out["ok"], true);
        assert_eq!(out["mode"], "context");
        assert_eq!(out["returnedFileCount"], 2);
        // Exact response of the stock relaiSearch explicit-context call,
        // including the last separator, byte count, and empty fourth line.
        assert_eq!(
            out["files"][0],
            json!({
                "path":"src/lib.rs",
                "sha256":"f918dc136669365a80d5c12127b9d17c002bfc6d85a4059945dc9b0bc6251ca0",
                "bytes":23,"lineCount":4,"matchCount":1,"returnedMatchCount":1,
                "ranges":[{"startLine":1,"endLine":4,"matchLines":[2],
                    "content":"one\nNeedle alpha\nthree\n","returnedBytes":23}]
            })
        );
        // The complementary unterminated file must never gain a newline.
        memory.files.insert(
            ("primary".into(), "src/lib.rs".into()),
            b"one\nNeedle alpha\nthree".to_vec(),
        );
        let out = call(&mut memory, &scope, args.as_object().unwrap()).unwrap();
        assert_eq!(out["files"][0]["lineCount"], 3);
        assert_eq!(out["files"][0]["ranges"][0]["returnedBytes"], 22);
        assert_eq!(
            out["files"][0]["ranges"][0]["content"],
            "one\nNeedle alpha\nthree"
        );
    }

    #[test]
    fn batch_uses_unique_terms_and_shared_limits_without_crossing_scope() {
        let (scope, mut memory) = fixture();
        let args = json!({"workspace":"repo","queries":["Needle","Needle","alpha"],"fixed":true,"mode":"compact","maxResults":2});
        let out = call(&mut memory, &scope, args.as_object().unwrap()).unwrap();
        assert_eq!(out["queryCount"], 2);
        assert_eq!(out["results"].as_array().unwrap().len(), 2);
        let bad = json!({"workspace":"other","pattern":"Needle"});
        assert_eq!(
            call(&mut memory, &scope, bad.as_object().unwrap()),
            Err(REFUSED)
        );
    }

    #[test]
    fn direct_scope_requires_the_owner_minted_root() {
        let (mut scope, mut memory) = fixture();
        assert!(SearchScope::direct("/tmp/approved".into(), scope.sources.clone()).is_err());
        assert!(SearchScope::configured("@filesystem".into(), scope.sources.clone()).is_err());
        scope =
            SearchScope::direct("/tmp/approved".into(), vec![scope.sources[0].clone()]).unwrap();
        let wrong = json!({"workspace":"@filesystem","root":"/tmp/different","pattern":"Needle"});
        assert_eq!(
            call(&mut memory, &scope, wrong.as_object().unwrap()),
            Err(REFUSED)
        );
        let missing = json!({"workspace":"@filesystem","pattern":"Needle"});
        assert_eq!(
            call(&mut memory, &scope, missing.as_object().unwrap()),
            Err(REFUSED)
        );
        let present = json!({"workspace":"@filesystem","root":"/tmp/approved","pattern":"Needle"});
        assert!(call(&mut memory, &scope, present.as_object().unwrap()).is_ok());
    }

    #[test]
    fn empty_auto_search_reports_the_existing_empty_tier() {
        let (scope, mut memory) = fixture();
        let args = json!({
            "workspace": "repo",
            "pattern": "not-present",
            "fixed": true
        });
        let out = call(&mut memory, &scope, args.as_object().unwrap()).unwrap();
        assert_eq!(out["mode"], "auto");
        assert_eq!(out["effectiveMode"], "compact");
        assert_eq!(out["autoTier"], "empty");
    }

    #[test]
    fn current_graph_guidance_orders_only_admitted_context_groups() {
        let source = SearchSource::primary("primary").unwrap();
        let scope = SearchScope::configured("repo".into(), vec![source.clone()]).unwrap();
        let mut memory = Memory {
            files: [
                (
                    ("primary".into(), "src/core.js".into()),
                    b"marker\nmarker\nmarker\nmarker\nmarker\nmarker\nmarker\nmarker\nmarker\nmarker\nmarker\n".to_vec(),
                ),
                (
                    ("primary".into(), "src/isolated.js".into()),
                    b"marker\nmarker\nmarker\nmarker\nmarker\nmarker\nmarker\nmarker\nmarker\nmarker\nmarker\n".to_vec(),
                ),
            ]
            .into_iter()
            .collect(),
        };
        let graph = SearchContext::current_graph(BTreeMap::from([
            ("src/core.js".into(), 120.0),
            ("src/foreign.js".into(), 500.0),
        ]))
        .unwrap();
        let args = json!({"workspace":"repo","pattern":"marker","fixed":true});
        let out =
            call_with_context(&mut memory, &scope, args.as_object().unwrap(), &graph).unwrap();
        assert_eq!(out["selectionStrategy"], "path-match-density-and-graph");
        assert_eq!(out["files"][0]["path"], "src/core.js");
        assert_eq!(
            out["next"],
            "Adaptive context is graph-prioritized using the cached structural index. Use relai_read only when a wider range or complete file is needed."
        );
    }

    #[test]
    fn owner_graph_receipt_requires_current_matching_configured_scope() {
        let source = SearchSource::primary("primary").unwrap();
        let scope = SearchScope::configured("repo".into(), vec![source]).unwrap();
        let receipt = SearchGraphReceipt::from_owner_cache(
            "repo",
            17,
            "current",
            BTreeMap::from([("src/core.js".into(), 120.0)]),
        )
        .unwrap();
        let context = SearchContext::from_current_graph(&scope, receipt).unwrap();
        assert_eq!(context.graph_score("src/core.js"), Some(120.0));

        assert!(
            SearchGraphReceipt::from_owner_cache("repo", 17, "stale", BTreeMap::new(),).is_err()
        );
        assert!(
            SearchGraphReceipt::from_owner_cache("repo", 0, "current", BTreeMap::new(),).is_err()
        );
        let mismatched =
            SearchGraphReceipt::from_owner_cache("other", 17, "current", BTreeMap::new()).unwrap();
        assert!(SearchContext::from_current_graph(&scope, mismatched).is_err());
    }

    #[test]
    fn owner_graph_receipt_cannot_bind_to_direct_filesystem_scope() {
        let source = SearchSource::primary("primary").unwrap();
        let scope = SearchScope::direct("/tmp/approved".into(), vec![source]).unwrap();
        let receipt = SearchGraphReceipt::from_owner_cache(
            "@filesystem",
            1,
            "current",
            BTreeMap::from([("src/core.js".into(), 1.0)]),
        )
        .unwrap();
        assert!(SearchContext::from_current_graph(&scope, receipt).is_err());
    }

    #[test]
    fn focused_auto_search_does_not_use_graph_guidance() {
        let source = SearchSource::primary("primary").unwrap();
        let scope = SearchScope::configured("repo".into(), vec![source]).unwrap();
        let mut memory = Memory {
            files: [
                (("primary".into(), "src/a.js".into()), b"marker\n".to_vec()),
                (("primary".into(), "src/b.js".into()), b"marker\n".to_vec()),
            ]
            .into_iter()
            .collect(),
        };
        let graph =
            SearchContext::current_graph(BTreeMap::from([("src/b.js".into(), 500.0)])).unwrap();
        let args = json!({"workspace":"repo","pattern":"marker","fixed":true});
        let out =
            call_with_context(&mut memory, &scope, args.as_object().unwrap(), &graph).unwrap();
        assert_eq!(out["autoTier"], "focused");
        assert_eq!(out["selectionStrategy"], "path-and-match-density");
    }

    #[test]
    fn graph_guidance_without_a_matching_admitted_path_is_not_claimed() {
        let source = SearchSource::primary("primary").unwrap();
        let scope = SearchScope::configured("repo".into(), vec![source]).unwrap();
        let mut memory = Memory {
            files: [(
                ("primary".into(), "src/a.js".into()),
                b"marker\n".repeat(21),
            )]
            .into_iter()
            .collect(),
        };
        let graph =
            SearchContext::current_graph(BTreeMap::from([("src/foreign.js".into(), 500.0)]))
                .unwrap();
        let args = json!({"workspace":"repo","pattern":"marker","fixed":true});
        let out =
            call_with_context(&mut memory, &scope, args.as_object().unwrap(), &graph).unwrap();
        assert_eq!(out["autoTier"], "moderate");
        assert_eq!(out["selectionStrategy"], "path-and-match-density");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn local_backend_uses_git_admission_and_pinned_reads() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/tracked.rs"), "needle tracked\n").unwrap();
        std::fs::write(root.join("src/untracked.rs"), "needle untracked\n").unwrap();
        std::fs::write(root.join("src/ignored.rs"), "needle ignored\n").unwrap();
        std::fs::write(root.join("secret.txt"), "needle secret\n").unwrap();
        std::fs::write(root.join(".gitignore"), "src/ignored.rs\n").unwrap();
        let git = Command::new("/usr/bin/git")
            .args(["init", "-q"])
            .current_dir(root)
            .status()
            .unwrap();
        assert!(git.success());
        let git = Command::new("/usr/bin/git")
            .args(["add", "src/tracked.rs", ".gitignore"])
            .current_dir(root)
            .status()
            .unwrap();
        assert!(git.success());

        let source = SearchSource::primary("primary").unwrap();
        let mut backend = LocalSearchBackend::from_root(source, root, Vec::new()).unwrap();
        assert!(backend.sources[0].git);
        let scope = backend.configured_scope("repo").unwrap();
        let invalid = json!({"workspace":"repo","pattern":"foo(?=bar)","mode":"compact"});
        let denied = call_installed(
            &mut backend,
            &scope,
            invalid.as_object().unwrap(),
            false,
            &mut || Ok(()),
        )
        .unwrap();
        assert_eq!(denied["ok"], false);
        assert!(
            denied["error"]
                .as_str()
                .unwrap()
                .starts_with("relai_search failed in source folder 1:")
        );
        assert!(denied.get("matches").is_none());
        let args = json!({"workspace":"repo","pattern":"needle","fixed":true,"mode":"compact"});
        let out = call(&mut backend, &scope, args.as_object().unwrap()).unwrap();
        let rows = out["matches"].as_array().unwrap();
        let paths = rows
            .iter()
            .filter_map(|row| row["path"].as_str())
            .collect::<Vec<_>>();
        assert!(paths.contains(&"src/tracked.rs"));
        assert!(paths.contains(&"src/untracked.rs"));
        assert!(!paths.contains(&"src/ignored.rs"));
        assert!(!paths.contains(&"secret.txt"));
        let body = backend
            .read_file(&scope.sources[0], "src/tracked.rs", MAX_FILE_BYTES)
            .unwrap();
        assert_eq!(body, b"needle tracked\n");

        // The same authorized listing and pinned descriptors can serve four
        // independent query readers while preserving result order and caps.
        backend.admit_collection_policy().unwrap();
        let mut args = json!({"workspace":"repo", "queries":["tracked","needle","none","ignored","missing"],
            "glob":"*.rs", "fixed":true,"mode":"compact","maxResults":10});
        let out = call(&mut backend, &scope, args.as_object().unwrap()).unwrap();
        assert_eq!(out["execution"]["parallelGroupCount"], 1);
        assert!((1..=4).contains(&out["execution"]["maxConcurrentSteps"].as_u64().unwrap()));
        assert_eq!(out["queryCount"], 5);
        assert_eq!(out["results"][0]["pattern"], "tracked");
        assert_eq!(out["results"][1]["matches"].as_array().unwrap().len(), 2);
        assert!(out["results"][3]["matches"].as_array().unwrap().is_empty());
        assert!(
            serde_json::to_string(&out)
                .unwrap()
                .find("src/ignored.rs")
                .is_none()
        );
        args["queries"] = json!(["^$", "^needle"]);
        args["fixed"] = json!(false);
        let out = call(&mut backend, &scope, args.as_object().unwrap()).unwrap();
        assert_eq!(out["results"][0]["matchCount"], 0);
        assert_eq!(out["results"][1]["matchCount"], 2);
        backend.verify_sources().unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn local_backend_falls_back_to_filesystem_without_git_and_rejects_symlink_escape() {
        use std::os::unix::fs::symlink;
        let directory = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("plain.txt"), "needle plain\n").unwrap();
        std::fs::write(outside.path().join("outside.txt"), "needle outside\n").unwrap();
        symlink(
            outside.path().join("outside.txt"),
            directory.path().join("link.txt"),
        )
        .unwrap();
        let source = SearchSource::primary("primary").unwrap();
        let mut backend =
            LocalSearchBackend::from_root(source, directory.path(), Vec::new()).unwrap();
        assert!(!backend.sources[0].git);
        let scope = backend.configured_scope("repo").unwrap();
        let args = json!({"workspace":"repo","pattern":"needle","fixed":true,"mode":"compact"});
        let out = call(&mut backend, &scope, args.as_object().unwrap()).unwrap();
        let paths = out["matches"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|row| row["path"].as_str())
            .collect::<Vec<_>>();
        assert_eq!(paths, vec!["plain.txt"]);
        assert!(
            backend
                .read_file(&scope.sources[0], "link.txt", MAX_FILE_BYTES)
                .is_err()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn local_backend_reports_oversized_admitted_files_as_incomplete_coverage() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("small.txt"), "needle small\n").unwrap();
        let large = std::fs::File::create(directory.path().join("large.txt")).unwrap();
        large.set_len(MAX_FILE_BYTES + 1).unwrap();

        let source = SearchSource::primary("primary").unwrap();
        let mut backend =
            LocalSearchBackend::from_root(source, directory.path(), Vec::new()).unwrap();
        let scope = backend.configured_scope("repo").unwrap();
        let args = json!({
            "workspace": "repo",
            "pattern": "needle",
            "fixed": true,
            "mode": "compact"
        });
        let out = call(&mut backend, &scope, args.as_object().unwrap()).unwrap();
        assert_eq!(out["truncated"], true);
        assert_eq!(out["unavailableFiles"], 1);
        assert_eq!(out["matches"][0]["path"], "small.txt");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn owner_backend_rechecks_named_root_and_policy() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("project");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("visible.txt"), "needle").unwrap();
        let source = SearchSource::primary("primary").unwrap();
        let mut backend = LocalSearchBackend::from_root(source.clone(), &root, vec![]).unwrap();
        backend.admit_collection_policy().unwrap();
        fs::write(root.join(".relaiignore"), "visible.txt\n").unwrap();
        assert!(backend.verify_sources().is_err());
        fs::remove_file(root.join(".relaiignore")).unwrap();
        backend.verify_sources().unwrap();
        fs::rename(&root, directory.path().join("old")).unwrap();
        fs::create_dir(&root).unwrap();
        fs::write(root.join("visible.txt"), "replacement").unwrap();
        assert!(backend.read_file(&source, "visible.txt", 1000).is_err());
        assert!(backend.verify_sources().is_err());
    }
    #[test]
    fn git_discovery_failure_or_broken_index_never_widens_to_walk() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("hidden.txt"), "must-not-fallback\n").unwrap();
        fs::write(root.join(".gitignore"), "hidden.txt\n").unwrap();
        assert!(
            Command::new("/usr/bin/git")
                .args(["init", "-q"])
                .current_dir(root)
                .status()
                .unwrap()
                .success()
        );
        let source = SearchSource::primary("primary").unwrap();
        let mut backend = LocalSearchBackend::from_root(source.clone(), root, Vec::new()).unwrap();
        fs::write(root.join(".git/index"), "broken-index").unwrap();
        assert_eq!(
            backend.list_files(&source, MAX_FILES),
            Err(BACKEND_UNAVAILABLE)
        );
        fs::write(root.join(".git/config"), "[invalid\n").unwrap();
        assert!(LocalSearchBackend::from_root(source, root, Vec::new()).is_err());
    }

    #[test]
    fn git_output_is_bounded_while_child_is_running() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(
            Command::new("/usr/bin/git")
                .args(["init", "-q"])
                .current_dir(root)
                .status()
                .unwrap()
                .success()
        );
        for i in 0..700 {
            fs::write(
                root.join(format!("entry-{i}-{}.txt", "a".repeat(140))),
                "ok\n",
            )
            .unwrap();
        }
        let held = pin_root(root).unwrap();
        let args = ["ls-files", "--others", "-z"];
        let deadline = Instant::now() + Duration::from_secs(4);
        assert!(git_output(&held, &args, deadline, 1024).is_err());
        let output = git_output(&held, &args, deadline, MAX_PATH_BYTES).unwrap();
        assert!(output.status.success() && output.stdout.len() > 64 * 1024);
        assert!(git_output(&held, &args, Instant::now(), MAX_PATH_BYTES).is_err());
    }

    #[test]
    fn filesystem_walk_counts_excluded_entries_and_stops_on_expired_budget() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..10 {
            fs::write(dir.path().join(format!("secret{i}.txt")), "ignored").unwrap();
        }
        let backend = LocalSearchBackend::from_root(
            SearchSource::primary("primary").unwrap(),
            dir.path(),
            vec!["*.txt".into()],
        )
        .unwrap();
        let root = &backend.sources[0];
        let listing = walk_paths(root, Instant::now() + Duration::from_secs(1), 5);
        assert!(listing.partial && listing.files.is_empty());
        let listing = walk_paths(root, Instant::now(), MAX_FILES);
        assert!(listing.partial && listing.files.is_empty());
    }

    #[test]
    fn ranking_hints_require_observed_ordinals_current_receipts_and_matching_read_digests() {
        let source = SearchSource::primary("primary").unwrap();
        let scope = SearchScope::configured("repo".into(), vec![source]).unwrap();
        let labels = ["src/visible.rs".to_owned()];
        let digest = format!("{:x}", Sha256::digest(b"marker\n"));
        let valid = json!({"masks":[5],"scores":[[0,20.0]],"generation":3,"freshness":"current","reads":[[0,digest,1,4]]});
        for (field, bad) in [
            ("scores", json!([[1, 10.0]])),
            ("scores", json!([[0, 25], [0, 5]])),
            ("scores", json!([[0, 999]])),
            ("scores", json!([["../private", 1]])),
            ("freshness", json!("dirty")),
            ("generation", json!(0)),
            ("reads", json!([[0, "wrong", 1, 4]])),
            ("masks", json!([8])),
            ("path", json!("../foreign")),
        ] {
            let mut malformed = valid.clone();
            malformed[field] = bad;
            assert!(decode_hints(malformed, &scope, &labels, true, true).is_err());
        }
        assert!(decode_hints(valid.clone(), &scope, &labels, false, true).is_err());
        assert!(decode_hints(valid.clone(), &scope, &labels, true, false).is_err());
        let hints = decode_hints(valid, &scope, &labels, true, true).unwrap();
        let key = ("primary".into(), "src/visible.rs".into());
        let mut backend = Memory {
            files: HashMap::from([(key, b"marker\n".to_vec())]),
        };
        let args = json!({"workspace":"repo","pattern":"marker","fixed":true});
        let searched =
            call_with_context(&mut backend, &scope, args.as_object().unwrap(), &hints).unwrap();
        assert_eq!(searched["matchCount"], 1);
        assert_eq!(searched["returnedRangeCount"], 0);
        backend.files.insert(
            ("primary".into(), "src/visible.rs".into()),
            b"marker changed\n".to_vec(),
        );
        let changed =
            call_with_context(&mut backend, &scope, args.as_object().unwrap(), &hints).unwrap();
        assert_eq!(changed["returnedRangeCount"], 1);
        assert_eq!(changed["files"][0]["path"], "src/visible.rs");
    }

    #[test]
    fn adaptive_tiers_and_explicit_context_have_the_stock_limits_and_keys() {
        let source = SearchSource::primary("primary").unwrap();
        let scope = SearchScope::configured("repo".into(), vec![source]).unwrap();
        for (count, tier, after, max_files, bytes) in [
            (20, "focused", 5, 20, 16384),
            (21, "moderate", 5, 10, 16384),
            (101, "broad", 4, 5, 12288),
        ] {
            let mut backend = Memory {
                files: HashMap::from([(
                    ("primary".into(), "src/file.txt".into()),
                    "marker\n".repeat(count).into_bytes(),
                )]),
            };
            let args = json!({"workspace":"repo","pattern":"marker","fixed":true});
            let value = call(&mut backend, &scope, args.as_object().unwrap()).unwrap();
            assert_eq!(value["autoTier"], tier);
            assert_eq!(value["contextAfter"], after);
            assert_eq!(value["maxFiles"], max_files);
            assert_eq!(value["maxBytes"], bytes);
            assert!(value.get("contexts").is_none() && value.get("contextSkipped").is_none());
            let args = json!({"workspace":"repo","pattern":"marker","groupByFile":false,"maxRangeLines":1});
            let value = call(&mut backend, &scope, args.as_object().unwrap()).unwrap();
            assert_eq!(value["mode"], "context");
            assert!(value.get("files").is_none() && value.get("autoTier").is_none());
            assert_eq!(value["contexts"][0]["content"], "marker");
            let args = json!({"workspace":"repo","pattern":"marker","mode":"compact","maxFiles":1});
            let value = call(&mut backend, &scope, args.as_object().unwrap()).unwrap();
            assert!(value.get("mode").is_none() && value.get("files").is_none());
        }
    }
}
