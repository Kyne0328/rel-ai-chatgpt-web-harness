//! Live listing only after separate, exact directory admission. Directory
//! authority never authorizes opening a descendant as a file or resource.
use crate::{linux, ordinary_navigation_label};
use icu_collator::{Collator, CollatorBorrowed, options::CollatorOptions};
use icu_locale_core::locale;
use regex::{RegexSet, RegexSetBuilder};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs::File, io, path::{Path, PathBuf}};

const MAX_IGNORE: u64 = 64 * 1024;
const MAX_PATTERNS: usize = 512;
const MAX_PATTERN_BYTES: usize = 512;
const MAX_NAMES: usize = 32_768;
const MAX_SNIFF_BYTES: usize = 16 * 1024 * 1024;
const MAX_DIRECTORY_REPLY: usize = 400 * 1024;
const MAX_DEPTH: usize = 64;
const FAILED: &str = "Granted directory unavailable.";
const POLICY: &str =
    "Collection policy is unavailable; existing collection facts must be preserved.";
const LIMIT: &str = "Granted directory listing exceeded its local work limit.";

const DEFAULT_EXCLUDED_NAMES: &[&str] = &[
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
    ".yarn/cache",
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
const DEFAULT_EXCLUDED_PATHS: &[&str] = &[
    "android/.gradle",
    "ios/Flutter/ephemeral",
    "macos/Flutter/ephemeral",
    "windows/flutter/ephemeral",
    "linux/flutter/ephemeral",
    ".claude/skills",
    ".agents/skills",
    ".superpowers",
    ".rel-ai-mcp",
    ".rel-ai-mcp-state",
    ".relai",
];
const KNOWN_TEXT_EXTENSIONS: &[&str] = &[
    ".js",
    ".jsx",
    ".ts",
    ".tsx",
    ".mts",
    ".cts",
    ".mjs",
    ".cjs",
    ".dart",
    ".py",
    ".pyi",
    ".go",
    ".rs",
    ".java",
    ".kt",
    ".kts",
    ".swift",
    ".cs",
    ".cpp",
    ".c",
    ".h",
    ".hpp",
    ".rb",
    ".php",
    ".css",
    ".scss",
    ".html",
    ".xml",
    ".yaml",
    ".yml",
    ".json",
    ".jsonc",
    ".md",
    ".txt",
    ".sql",
    ".sh",
    ".bat",
    ".ps1",
    ".psm1",
    ".psd1",
    ".toml",
    ".ini",
    ".cfg",
    ".conf",
    ".lock",
    ".hcl",
    ".tf",
    ".tfvars",
    ".markdown",
    ".mdx",
    ".dockerfile",
    ".graphql",
    ".gql",
    ".proto",
    ".r",
    ".asm",
    ".s",
    ".gd",
    ".nix",
    ".hs",
    ".lhs",
    ".jl",
    ".clj",
    ".cljs",
    ".cljc",
    ".edn",
    ".groovy",
    ".pl",
    ".pm",
    ".t",
    ".svg",
    ".csv",
    ".tsv",
    ".properties",
    ".gradle",
    ".vue",
    ".svelte",
    ".env",
    ".example",
    ".template",
];

pub(crate) struct Grants {
    pub(crate) paths: BTreeSet<String>,
    exclusions: Vec<String>,
}

impl Grants {
    pub(crate) fn new(paths: Vec<String>, exclusions: Vec<String>) -> Result<Self, &'static str> {
        let mut exact = BTreeSet::new();
        for path in paths {
            if !ordinary_navigation_label(&path) || !exact.insert(path) {
                return Err("Invalid or duplicate directory Read grant.");
            }
        }
        check_patterns(exclusions.iter().map(String::as_str))?;
        Ok(Self {
            paths: exact,
            exclusions,
        })
    }

    pub(crate) fn list(
        &self,
        root: &File,
        selector: &str,
        limit: usize,
        budget: &mut Budget,
    ) -> Result<Value, &'static str> {
        if !self.paths.contains(selector) || !(1..=20_000).contains(&limit) {
            return Err(FAILED);
        }
        let dir = linux::open_directory(root, selector).map_err(|_| FAILED)?;
        let before = linux::directory_stamp(&dir).map_err(|_| FAILED)?;
        let item = list_selected(
            &dir,
            selector,
            limit,
            &self.exclusions,
            budget,
            Mode::Standalone,
            None,
        )?;
        let current = linux::open_directory(root, selector).map_err(|_| FAILED)?;
        if linux::directory_stamp(&current).map_err(|_| FAILED)? != before {
            return Err(FAILED);
        }
        Ok(item)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Mode {
    Standalone,
    Installed,
}

/// List one directory that the installed host already authorized and pinned.
/// The label is for display only. The host retains its principal and workspace
/// namespace checks and verifies them again before releasing this result.
pub fn call_admitted_directory(
    workspace: &str,
    label: &str,
    directory: &File,
    limit: usize,
    exclusions: &[String],
) -> Result<Value, &'static str> {
    use rustix::fs::{OFlags, fcntl_getfl};
    if workspace.is_empty() || workspace.len() > 1000 || matches!(workspace, "." | "..") ||
        workspace.contains(['/', '\\', ':']) || workspace.chars().any(|c| c.is_control() ||
        matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')) ||
        !ordinary_navigation_label(label) || label.len() > 512 || label.split('/').count()>8 ||
        !label.split('/').all(|part| !part.is_empty() && part.len()<=128 && part.as_bytes()[0].is_ascii_alphanumeric()
            && part.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))) ||
        !(1..=1_000).contains(&limit) { return Err(FAILED); }
    check_patterns(exclusions.iter().map(String::as_str))?;
    let flags = fcntl_getfl(directory).map_err(|_| FAILED)?;
    if flags & OFlags::RWMODE != OFlags::RDONLY
        || flags.contains(OFlags::PATH)
        || !directory.metadata().map_err(|_| FAILED)?.is_dir()
    {
        return Err(FAILED);
    }
    let item = list_selected(
        directory,
        label,
        limit,
        exclusions,
        &mut Budget::default(),
        Mode::Installed,
        None,
    )?;
    let truncated = item["truncated"] == true;
    let mut result = json!({"ok":true,"workspace":workspace,"items":[item],"skipped":[],
        "requestedCount":1,"returnedCount":1});
    if truncated {
        result["truncated"] = json!(true);
    }
    Ok(result)
}

/// Owner-derived directory bases used only to omit service-private names.
/// No pathname here is used for file I/O; the walker stays on its held fd.
#[derive(Clone, Copy)]
pub(super) struct PrivateDirectory<'a> {
    pub(super) bases: &'a [&'a Path],
    pub(super) protected: &'a BTreeSet<PathBuf>,
}

impl PrivateDirectory<'_> {
    fn blocks(&self, relative: &str) -> bool {
        self.bases.iter().any(|base| {
            let candidate = base.join(relative);
            self.protected.iter().any(|root| candidate.starts_with(root))
        })
    }
}

/// Take the same installed policy/collection path for a directory already
/// admitted by the native configured Read action.
pub(super) fn list_configured(
    dir: &File,
    label: &str,
    limit: usize,
    exclusions: &[String],
    budget: &mut Budget,
    private: Option<PrivateDirectory<'_>>,
) -> Result<Value, &'static str> {
    list_selected(dir, label, limit, exclusions, budget, Mode::Installed, private)
}

fn list_selected(
    dir: &File,
    label: &str,
    limit: usize,
    exclusions: &[String],
    budget: &mut Budget,
    mode: Mode,
    private: Option<PrivateDirectory<'_>>,
) -> Result<Value, &'static str> {
    let before = linux::directory_stamp(dir).map_err(|_| FAILED)?;
    if private.is_some_and(|scope| scope.blocks(".relaiignore")) {
        return Err(POLICY);
    }
    let ignore = ignore_bytes(dir)?;
    let excluded = excludes(exclusions, &ignore, mode)?;
    let collator = Collator::try_new(locale!("en-US").into(), CollatorOptions::default())
        .map_err(|_| FAILED)?;
    let mut tree = Walk {
        dir,
        label,
        excluded,
        collator,
        budget,
        limit,
        mode,
        private,
        files: Vec::new(),
        skipped: Vec::new(),
        reply_bytes: 0,
    };
    tree.list("", 0)?;
    if ignore_bytes(dir)? != ignore || linux::directory_stamp(dir).map_err(|_| FAILED)? != before {
        return Err(FAILED);
    }
    Ok(
        json!({"type":"directory","path":label,"files":tree.files,"fileCount":tree.files.len(),
        "skipped":tree.skipped,"truncated":tree.files.len()>=limit}),
    )
}

pub(crate) struct Budget {
    entries: usize,
    sniff: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            entries: MAX_NAMES,
            sniff: MAX_SNIFF_BYTES,
        }
    }
}

fn check_patterns<'a>(patterns: impl Iterator<Item = &'a str>) -> Result<(), &'static str> {
    for (index, pattern) in patterns.enumerate() {
        if index == MAX_PATTERNS || pattern.len() > MAX_PATTERN_BYTES || pattern.contains('\0') {
            return Err(POLICY);
        }
    }
    Ok(())
}

fn ignore_bytes(dir: &File) -> Result<Vec<u8>, &'static str> {
    match linux::with_stable_read(dir, ".relaiignore", MAX_IGNORE, |reader, len| {
        let mut raw = Vec::with_capacity(len as usize);
        reader.read_to_end(&mut raw)?;
        if raw.len() as u64 != len {
            return Err(io::Error::other("policy changed"));
        }
        Ok(raw)
    }) {
        Ok(bytes) => Ok(bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(_) => Err(POLICY),
    }
}

// Stock normalizes configured patterns twice (once on input and once
// after combining them with defaults and .relaiignore); file rules once.
fn normalize_rule(raw: &str) -> String {
    let slashes = raw.replace('\\', "/");
    let p = slashes.trim_matches(js_space);
    p.strip_prefix("./")
        .unwrap_or(p)
        .trim_end_matches('/')
        .to_owned()
}

fn excludes(config: &[String], ignore: &[u8], mode: Mode) -> Result<RegexSet, &'static str> {
    let raw: std::borrow::Cow<'_, str> = match mode {
        Mode::Installed => String::from_utf8_lossy(ignore),
        Mode::Standalone => std::str::from_utf8(ignore).map_err(|_| POLICY)?.into(),
    };
    let prepared: Vec<String>;
    let config = if mode == Mode::Installed {
        prepared = config.iter().map(|p| normalize_rule(p)).collect();
        prepared.as_slice()
    } else {
        config
    };
    let patterns: Vec<_> = DEFAULT_EXCLUDED_PATHS
        .iter()
        .copied()
        .chain(config.iter().map(String::as_str))
        .chain(
            raw.lines()
                .map(|line| line.split('#').next().unwrap_or_default()),
        )
        .map(|p| p.trim_matches(js_space))
        .filter(|p| !p.is_empty())
        .collect();
    check_patterns(patterns.iter().copied())?;
    let rules = patterns.iter().filter_map(|raw| {
        let normalized = normalize_rule(raw);
        let p = if mode == Mode::Installed {
            normalized.trim_matches(js_space)
        } else {
            normalized.as_str()
        };
        let (prefix, body) = p
            .strip_prefix('/')
            .map_or(("(?:^|/)", p), |tail| ("^", tail));
        if body.is_empty() {
            return None;
        }
        let pattern = body
            .split('*')
            .map(regex::escape)
            .collect::<Vec<_>>()
            .join(r"[^\r\n\x{2028}\x{2029}]*");
        Some(format!("{prefix}{pattern}(?:/|$)"))
    });
    RegexSetBuilder::new(rules)
        .size_limit(2 * 1024 * 1024)
        .build()
        .map_err(|_| POLICY)
}

fn js_space(c: char) -> bool {
    c == '\u{feff}' || (c != '\u{0085}' && c.is_whitespace())
}

pub(crate) fn protected(relative: &str) -> bool {
    let lower = relative.to_lowercase();
    if lower.split('/').any(|p| {
        matches!(
            p,
            ".git"
                | ".ssh"
                | ".aws"
                | ".azure"
                | ".kube"
                | "secret"
                | "secrets"
                | "credential"
                | "credentials"
        )
    }) {
        return true;
    }
    let leaf = lower.rsplit('/').next().unwrap_or_default();
    ([".env", ".env.", ".env-"]
        .iter()
        .any(|p| leaf == *p || (*p != ".env" && leaf.starts_with(p)))
        && !matches!(
            leaf,
            ".env.example" | ".env.template" | ".env.sample" | ".env.defaults"
        ))
        || matches!(
            leaf,
            "id_rsa" | "id_ed25519" | ".npmrc" | ".pypirc" | ".netrc" | "kubeconfig"
        )
        || matches!(extension(leaf), ".pem" | ".key" | ".p12" | ".pfx")
        || ["secret.", "secrets.", "credential.", "credentials."]
            .iter()
            .any(|p| leaf.starts_with(p))
        || (leaf.ends_with(".json")
            && (leaf.starts_with("firebase-adminsdk") || leaf.starts_with("service-account")))
        || lower.contains("gcloud/credentials")
}

fn extension(name: &str) -> &str {
    name.rfind('.')
        .filter(|n| *n > 0)
        .map_or("", |n| &name[n..])
}

struct Walk<'a> {
    mode: Mode,
    private: Option<PrivateDirectory<'a>>,
    dir: &'a File,
    label: &'a str,
    excluded: RegexSet,
    collator: CollatorBorrowed<'static>,
    budget: &'a mut Budget,
    limit: usize,
    files: Vec<String>,
    skipped: Vec<Value>,
    reply_bytes: usize,
}

impl Walk<'_> {
    fn record(&mut self, relative: &str, reason: Option<(&str, bool)>) -> Result<(), &'static str> {
        let label = if self.label == "." {
            relative.to_owned()
        } else {
            format!("{}/{relative}", self.label)
        };
        let row = reason.map(|(reason, unavailable)| {
            let mut row = json!({"path":label,"reason":reason});
            if unavailable {
                row["unavailable"] = json!(true);
            }
            row
        });
        let length = match &row {
            Some(row) => serde_json::to_vec(row).map_err(|_| FAILED)?.len(),
            None => serde_json::to_vec(&label).map_err(|_| FAILED)?.len(),
        };
        self.reply_bytes = self.reply_bytes.checked_add(length + 1).ok_or(LIMIT)?;
        if self.reply_bytes > MAX_DIRECTORY_REPLY {
            return Err(LIMIT);
        }
        if let Some(row) = row {
            self.skipped.push(row);
        } else {
            self.files.push(label);
        }
        Ok(())
    }

    fn list(&mut self, parent: &str, depth: usize) -> Result<(), &'static str> {
        if depth > MAX_DEPTH {
            return Err(LIMIT);
        }
        let dir = linux::open_directory(self.dir, if parent.is_empty() { "." } else { parent })
            .map_err(|_| FAILED)?;
        let before = linux::directory_stamp(&dir).map_err(|_| FAILED)?;
        let mut names = Vec::new();
        for entry in rustix::fs::Dir::read_from(&dir).map_err(|_| FAILED)? {
            let entry = entry.map_err(|_| FAILED)?;
            let name = entry.file_name().to_str().map_err(|_| FAILED)?;
            if matches!(name, "." | "..") {
                continue;
            }
            self.budget.entries = self.budget.entries.checked_sub(1).ok_or(LIMIT)?;
            if name.contains('\\') || name.chars().any(|c| c.is_control() || matches!(c,
                '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')) {
                return Err(FAILED);
            }
            names.push((name.to_owned(), entry.file_type()));
        }
        names.sort_by(|(a, _), (b, _)| self.collator.compare(a, b).then_with(|| a.cmp(b)));
        // Different collation implementations or initial readdir orders may
        // break an exact tie differently. Never claim a portable order there.
        if self.mode == Mode::Installed
            && names
                .windows(2)
                .any(|w| self.collator.compare(&w[0].0, &w[1].0).is_eq())
        {
            return Err(FAILED);
        }
        for (name, kind) in names {
            if self.files.len() >= self.limit {
                break;
            }
            let rel = if parent.is_empty() {
                name.clone()
            } else {
                format!("{parent}/{name}")
            };
            if rel.len() > 4096 {
                return Err(LIMIT);
            }
            // The current service's private paths are never enumerated or
            // sniffed, even below a wider opted-in root. Do not disclose
            // their profile-owned names in a skipped-path receipt.
            if self.private.is_some_and(|scope| scope.blocks(&rel)) {
                continue;
            }
            // Filter before attempting to read or traverse; only the label and
            // reason are observable in the explicitly granted listing.
            let reason = if protected(&rel) {
                Some("blocked sensitive path")
            } else if DEFAULT_EXCLUDED_NAMES.contains(&name.as_str())
                || DEFAULT_EXCLUDED_NAMES.contains(&rel.as_str())
            {
                Some("excluded generated/cache folder")
            } else if self.excluded.is_match(&rel)
                || self.mode == Mode::Standalone
                    && matches!(
                        name.to_ascii_lowercase().as_str(),
                        ".codex" | ".codex-plugin" | ".agents" | ".claude" | ".superpowers"
                    )
            {
                Some("excluded by context policy")
            } else if kind == rustix::fs::FileType::Symlink {
                Some("symlink skipped")
            } else {
                None
            };
            if let Some(reason) = reason {
                self.record(&rel, Some((reason, false)))?;
                continue;
            }
            if kind == rustix::fs::FileType::Directory {
                self.list(&rel, depth + 1)?;
                continue;
            }
            if rel.starts_with("..") {
                self.record(&rel, Some(("escapes workspace", false)))?;
                continue;
            }
            let sniff = !KNOWN_TEXT_EXTENSIONS.contains(&extension(&name.to_lowercase()));
            // Do not turn an unknown filesystem type into content authorization.
            // The descriptor implementation independently verifies regular type.
            if !matches!(
                kind,
                rustix::fs::FileType::RegularFile | rustix::fs::FileType::Unknown
            ) {
                continue;
            }
            if self.mode == Mode::Installed && kind == rustix::fs::FileType::Unknown {
                return Err(FAILED);
            }
            if sniff {
                self.budget.sniff = self.budget.sniff.checked_sub(8000).ok_or(LIMIT)?;
            }
            match linux::probe_regular(self.dir, &rel, sniff) {
                Ok(true) => self.record(&rel, Some(("binary-looking file", false)))?,
                Ok(false) => self.record(&rel, None)?,
                Err(_) if self.mode == Mode::Installed => return Err(FAILED),
                Err(_) => self.record(&rel, Some(("File unavailable.", true)))?,
            }
        }
        let reopened =
            linux::open_directory(self.dir, if parent.is_empty() { "." } else { parent })
                .map_err(|_| FAILED)?;
        if linux::directory_stamp(&reopened).map_err(|_| FAILED)? != before {
            return Err(FAILED);
        }
        Ok(())
    }
}
