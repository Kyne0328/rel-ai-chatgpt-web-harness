//! Live listing only after separate, exact directory admission. Directory
//! authority never authorizes opening a descendant as a file or resource.
use crate::{linux, ordinary_navigation_label};
use icu_collator::{Collator, CollatorBorrowed, options::CollatorOptions};
use icu_locale_core::locale;
use regex::{RegexSet, RegexSetBuilder};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs::File, io};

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
        let ignore = ignore_bytes(&dir)?;
        let excluded = excludes(&self.exclusions, &ignore)?;
        let collator = Collator::try_new(locale!("en-US").into(), CollatorOptions::default())
            .map_err(|_| FAILED)?;
        let mut tree = Walk {
            dir: &dir,
            label: selector,
            excluded,
            collator,
            budget,
            limit,
            files: Vec::new(),
            skipped: Vec::new(),
            reply_bytes: 0,
        };
        tree.list("", 0)?;
        let current = linux::open_directory(root, selector).map_err(|_| FAILED)?;
        if linux::directory_stamp(&current).map_err(|_| FAILED)? != before
            || ignore_bytes(&dir)? != ignore
        {
            return Err(FAILED);
        }
        Ok(json!({
            "type":"directory", "path":selector, "files":tree.files, "fileCount":tree.files.len(),
            "skipped":tree.skipped, "truncated":tree.files.len() >= limit
        }))
    }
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

fn excludes(config: &[String], ignore: &[u8]) -> Result<RegexSet, &'static str> {
    let raw = std::str::from_utf8(ignore).map_err(|_| POLICY)?;
    let patterns: Vec<_> = DEFAULT_EXCLUDED_PATHS
        .iter()
        .copied()
        .chain(config.iter().map(String::as_str))
        .chain(
            raw.lines()
                .map(|line| line.split('#').next().unwrap_or_default()),
        )
        .map(|pattern| pattern.trim_matches(js_space))
        .filter(|p| !p.is_empty())
        .collect();
    check_patterns(patterns.iter().copied())?;
    let rules = patterns.iter().filter_map(|raw| {
        let normalized = raw.replace('\\', "/");
        let p = normalized
            .strip_prefix("./")
            .unwrap_or(&normalized)
            .trim_end_matches('/');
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

fn protected(relative: &str) -> bool {
    if relative.split('/').any(|p| {
        matches!(
            p.to_ascii_lowercase().as_str(),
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
    let lower = relative.to_lowercase();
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
        let label = format!("{}/{relative}", self.label);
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
            // Filter before attempting to read or traverse; only the label and
            // reason are observable in the explicitly granted listing.
            let reason = if protected(&rel) {
                Some("blocked sensitive path")
            } else if DEFAULT_EXCLUDED_NAMES.contains(&name.as_str())
                || DEFAULT_EXCLUDED_NAMES.contains(&rel.as_str())
            {
                Some("excluded generated/cache folder")
            } else if self.excluded.is_match(&rel)
                || matches!(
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
            if sniff {
                self.budget.sniff = self.budget.sniff.checked_sub(8000).ok_or(LIMIT)?;
            }
            match linux::probe_regular(self.dir, &rel, sniff) {
                Ok(true) => self.record(&rel, Some(("binary-looking file", false)))?,
                Ok(false) => self.record(&rel, None)?,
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
