//! Manifest-backed validation *preview*. It accepts the contents of a bounded,
//! disposable snapshot and does not open, execute, persist, sign, or authorize
//! anything. In particular, an inferred npm check is not permission to run it.
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::LazyLock,
};

pub const MAX_FRAME: usize = 512 * 1024;
const MAX_FILES: usize = 256;
const MAX_SCRIPTS: usize = 64;
const MAX_MANIFEST: usize = 48 * 1024;
const MAX_PATH: usize = 240;
const MAX_PATHS: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    Quick,
    Standard,
    Release,
}

impl Level {
    fn key(self) -> &'static str {
        match self {
            Self::Quick => "quick",
            Self::Standard => "standard",
            Self::Release => "release",
        }
    }
}

#[derive(Default)]
struct Package {
    id: String,
    dir: String,
    ecosystem: &'static str,
    scripts: BTreeMap<String, String>,
    dependencies: BTreeSet<String>,
}

#[derive(Default)]
struct Snapshot {
    files: BTreeSet<String>,
    packages: Vec<Package>,
    broken_root_package: bool,
}

#[derive(Clone)]
struct Unit {
    id: String,
    package: String,
    cwd: String,
    command: String,
    kind: &'static str,
    cost: u8,
    manifest: bool,
    known_operational: bool,
}

impl Unit {
    fn reference(&self) -> &str {
        if self.manifest {
            &self.id
        } else {
            &self.command
        }
    }
}

const NON_VALIDATION: &[&str] = &[
    "migration",
    "benchmark",
    "service",
    "release",
    "setup",
    "cleanup",
    "generator",
    "package",
];
static SCRIPT_REF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?-u:\b)npm(?:\.cmd)?\s+(?:(?:run|run-script)\s+)?([A-Za-z0-9:_-]+)")
        .expect("constant script match")
});
static TEST_ALIAS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^npm(?:\.cmd)?\s+(?:run|run-script)\s+([A-Za-z0-9:_-]+)$")
        .expect("constant alias match")
});
static BUILD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(next|vite|nuxt|astro|remix|svelte-kit|react-scripts|webpack|parcel)\b")
        .expect("constant build match")
});

fn classify(name: &str, body: &str) -> &'static str {
    // Ordering mirrors checkCatalog.js; migration wins over e.g. test:db,
    // while test:release remains a test unless its body signals otherwise.
    static RULES: LazyLock<Vec<(Regex, bool, &str)>> = LazyLock::new(|| {
        [
            (r"^benchmark(?::|$)", true, "benchmark"),
            (r"^(?:watch|dev|start|serve)(?::|$)", true, "service"),
            (r"^(?:release|publish|deploy)(?::|$)", true, "release"),
            (
                r"^(?:fetch|install|postinstall|setup|init)(?::|$)",
                true,
                "setup",
            ),
            (r"^clean(?::|$)", true, "cleanup"),
            (r"^(?:generate|prepare)(?::|$)", true, "generator"),
            (r"^(?:dist|package|electron:dist)(?::|$)", true, "package"),
            (
                r"migrat|prisma\s+(?:migrate|db push)|sequelize.*db:migrate",
                false,
                "migration",
            ),
            (
                r"^test(?::|$)|^(?:spec|smoke|acceptance)(?::|$)",
                true,
                "test",
            ),
            (r"^type.?check(?::|$)", true, "typecheck"),
            (r"^lint(?::|$)", true, "lint"),
            (r"^format(?::|$)", true, "format"),
            (
                r"^check(?::|$)|^verify(?::|$)|^validate(?::|$)",
                true,
                "verification",
            ),
            (r"dead.?code|\bknip\b|unused", false, "dead_code"),
            (r"security|audit|snyk|semgrep", false, "security"),
            (r"type.?check|\btsc(?:\s|$)", false, "typecheck"),
            (r"\blint\b|\beslint\b|\bruff\s+check\b", false, "lint"),
            (r"format|prettier", false, "format"),
            (r"build|compile|bundle", false, "build"),
            (
                r"\b(?:jest|vitest|mocha|pytest)\b|\b(?:cargo|go|flutter)\s+test\b",
                false,
                "test",
            ),
        ]
        .into_iter()
        .map(|(pattern, name, kind)| {
            (
                Regex::new(pattern).expect("constant check match"),
                name,
                kind,
            )
        })
        .collect()
    });
    let name = name.to_lowercase();
    let combined = format!("{name} {}", body.to_lowercase());
    RULES
        .iter()
        .find(|(rule, only_name, _)| rule.is_match(if *only_name { &name } else { &combined }))
        .map_or("other", |(_, _, kind)| *kind)
}

fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_PATH
        && !path.contains(':')
        && !path.chars().any(char::is_control)
        && !path.split('/').any(|part| {
            part.is_empty() || part == "." || part == ".." || part.eq_ignore_ascii_case(".git")
        })
}

fn path_list(value: Option<&Value>) -> Result<Vec<String>, &'static str> {
    let Some(value) = value else {
        return Ok(vec![]);
    };
    let array = value
        .as_array()
        .filter(|x| x.len() <= MAX_PATHS)
        .ok_or("Expected a bounded path array.")?;
    let mut seen = HashSet::new();
    let mut paths = vec![];
    for raw in array {
        let raw = raw.as_str().ok_or("Expected a text path.")?;
        let normalized = js_trim(raw).replace('\\', "/");
        let item = normalized.strip_prefix("./").unwrap_or(&normalized);
        if item.is_empty() {
            continue;
        }
        if !valid_path(item) {
            return Err("Expected a canonical repository-relative path.");
        }
        if seen.insert(item.to_owned()) {
            paths.push(item.into());
        }
    }
    Ok(paths)
}

fn script_identifier(s: &str) -> bool {
    s.len() <= 80
        && s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_:.-".contains(&c))
}

fn package_manifest(text: &str, build: &mut Package) -> Result<bool, &'static str> {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return Ok(false);
    };
    let Some(pkg) = value.as_object() else {
        return Ok(false);
    };
    if let Some(scripts) = pkg.get("scripts") {
        let scripts = scripts
            .as_object()
            .filter(|o| o.len() <= MAX_SCRIPTS)
            .ok_or("Expected bounded npm scripts.")?;
        for (name, body) in scripts {
            if !script_identifier(name) {
                return Err("Unsupported npm script name.");
            }
            let body = body
                .as_str()
                .filter(|s| s.len() <= 8192 && !s.contains('\0'))
                .ok_or("Expected bounded npm script text.")?;
            build.scripts.insert(name.clone(), body.to_owned());
        }
    }
    for section in ["dependencies", "devDependencies"] {
        if let Some(entries) = pkg.get(section).and_then(Value::as_object) {
            build.dependencies.extend(entries.keys().cloned());
        }
    }
    Ok(true)
}

impl Snapshot {
    fn parse(value: Option<&Value>) -> Result<Self, &'static str> {
        let files = value
            .and_then(Value::as_array)
            .filter(|a| a.len() <= MAX_FILES)
            .ok_or("Expected a bounded disposable file list.")?;
        let mut result = Self::default();
        let mut manifest_count = 0;
        for item in files {
            let record = item
                .as_object()
                .filter(|r| r.keys().all(|k| ["path", "text"].contains(&k.as_str())))
                .ok_or("Unexpected disposable file field.")?;
            let path = record
                .get("path")
                .and_then(Value::as_str)
                .filter(|p| !p.contains('\\') && valid_path(p))
                .ok_or("Expected a canonical repository-relative path.")?;
            if !result.files.insert(path.to_owned()) {
                return Err("Duplicate disposable file path.");
            }
            let (dir, name) = path.rsplit_once('/').unwrap_or((".", path));
            // Topology's existing depth/skip policy is reflected for supplied
            // manifest records, not by probing the actual filesystem.
            if dir != "." && (dir.split('/').count() > 6 || dir.split('/').any(skipped_dir)) {
                continue;
            }
            let ecosystem = match name {
                "package.json" => "npm",
                "pubspec.yaml" => "flutter",
                "go.mod" => "go",
                "Cargo.toml" => "cargo",
                "pyproject.toml" | "requirements.txt" => "python",
                "Makefile" => "make",
                _ => {
                    if record.contains_key("text") {
                        return Err("Only package.json text is read by this preview.");
                    }
                    continue;
                }
            };
            manifest_count += 1;
            if manifest_count > 64 {
                return Err("Too many disposable manifests.");
            }
            let mut pkg = Package {
                id: format!("{ecosystem}:{}", if dir == "." { "root" } else { dir }),
                ecosystem,
                dir: dir.into(),
                ..Default::default()
            };
            if name == "package.json" {
                let text = record
                    .get("text")
                    .and_then(Value::as_str)
                    .filter(|s| s.len() <= MAX_MANIFEST)
                    .ok_or("Expected bounded package.json text.")?;
                if !package_manifest(text, &mut pkg)? && dir == "." {
                    result.broken_root_package = true;
                }
            } else if record.contains_key("text") {
                return Err("Only package.json text is read by this preview.");
            }
            // Records use the upstream topology manifest order (provided by
            // the fixture, not guessed with a different locale collation).
            result.packages.push(pkg);
        }
        Ok(result)
    }

    fn package_for(&self, path: &str) -> Option<&Package> {
        self.packages
            .iter()
            .filter(|pkg| {
                pkg.dir == "."
                    || pkg.dir == path
                    || path
                        .strip_prefix(pkg.dir.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
            })
            .fold(None, |best, pkg| {
                if best.is_none_or(|p: &Package| p.dir.len() < pkg.dir.len()) {
                    Some(pkg)
                } else {
                    best
                }
            })
    }
}

fn skipped_dir(name: &str) -> bool {
    const CACHES: &[&str] = &[
        ".git",
        "node_modules",
        "dist",
        "build",
        "coverage",
        ".next",
        ".nuxt",
        ".turbo",
        ".cache",
        ".relai",
        ".rel-ai",
        "state",
    ];
    CACHES.contains(&name)
        || ["secret", "credential", "token", "private", "keychain"]
            .iter()
            .any(|pattern| name.to_ascii_lowercase().contains(pattern))
}

fn references(body: &str) -> impl Iterator<Item = &str> {
    SCRIPT_REF
        .captures_iter(body)
        .filter_map(|m| m.get(1).map(|s| s.as_str()))
}

fn reaches(scripts: &BTreeMap<String, String>, start: &str, target: &str) -> bool {
    let mut seen = HashSet::new();
    let mut pending = vec![start];
    while let Some(name) = pending.pop() {
        if !seen.insert(name) {
            continue;
        }
        if let Some(body) = scripts.get(name) {
            for call in references(body) {
                if call == target {
                    return true;
                }
                pending.push(call);
            }
        }
    }
    false
}

fn operational(scripts: &BTreeMap<String, String>, start: &str) -> bool {
    let mut seen = HashSet::new();
    let mut pending = vec![start.to_owned()];
    while let Some(name) = pending.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        let Some(body) = scripts.get(&name) else {
            continue;
        };
        if NON_VALIDATION.contains(&classify(&name, body)) {
            return true;
        }
        pending.extend(
            references(body)
                .filter(|r| scripts.contains_key(*r))
                .map(str::to_owned),
        );
        for prefix in ["pre", "post"] {
            // Only follow explicit hook bodies. This is a preview hint, not a
            // proof that ordinary npm scripts or lifecycle hooks are harmless.
            let hook = format!("{prefix}{name}");
            if scripts.contains_key(&hook) {
                pending.push(hook);
            }
        }
    }
    false
}

fn catalog(snapshot: &Snapshot) -> Vec<Unit> {
    let mut units = vec![];
    for pkg in &snapshot.packages {
        let defaults: &[(&str, &str, &str)] = match pkg.ecosystem {
            "flutter" => &[
                ("analyze", "flutter analyze", "typecheck"),
                ("test", "flutter test", "test"),
            ],
            "go" => &[
                ("test", "go test ./...", "test"),
                ("build", "go build ./...", "build"),
            ],
            "cargo" => &[
                ("test", "cargo test", "test"),
                ("build", "cargo build", "build"),
                ("clippy", "cargo clippy", "lint"),
            ],
            "python" => &[("test", "python -m pytest", "test")],
            _ => &[],
        };
        let mut add = |name: &str, command: String, kind, known_operational| {
            units.push(Unit {
                id: format!("{}:{name}", pkg.id),
                package: pkg.id.clone(),
                cwd: pkg.dir.clone(),
                command,
                kind,
                cost: match kind {
                    "build" | "security" | "dead_code" => 3,
                    "test" => 2,
                    _ => 1,
                },
                known_operational,
                manifest: true,
            });
        };
        if pkg.ecosystem == "npm" {
            for (name, body) in &pkg.scripts {
                add(
                    name,
                    if name == "test" {
                        "npm test".into()
                    } else {
                        format!("npm run {name}")
                    },
                    classify(name, body),
                    operational(&pkg.scripts, name),
                );
            }
        } else {
            for (name, command, kind) in defaults {
                add(name, (*command).into(), *kind, false);
            }
        }
    }
    units
}

fn root_checks(snapshot: &Snapshot, level: Level) -> Vec<String> {
    let mut result: Vec<String> = vec![];
    if let Some(pkg) = snapshot
        .packages
        .iter()
        .find(|p| p.dir == "." && p.ecosystem == "npm")
    {
        let scripts = &pkg.scripts;
        let has = |name| scripts.get(name).is_some_and(|body| !body.is_empty());
        let tools_present = snapshot.files.contains("src/tools.js");
        if level == Level::Release && has("test:all") {
            result.push("npm run test:all".into());
            if has("electron:build") && !reaches(scripts, "test:all", "electron:build") {
                result.push("npm run electron:build".into());
            } else if has("build") && !reaches(scripts, "test:all", "build") {
                result.push("npm run build".into());
            }
        } else if snapshot.broken_root_package {
            if level == Level::Quick && tools_present {
                result.push("node --check src/tools.js".into());
            }
        } else {
            let test = level != Level::Quick && has("test");
            if level == Level::Quick && has("check:quick") {
                result.push("npm run check:quick".into());
            } else if has("check") && !(test && reaches(scripts, "test", "check")) {
                result.push("npm run check".into());
            } else if level == Level::Quick && tools_present {
                result.push("node --check src/tools.js".into());
            }
            if test {
                let cmd = TEST_ALIAS
                    .captures(js_trim(&scripts["test"]))
                    .map_or_else(|| "npm test".into(), |m| format!("npm run {}", &m[1]));
                result.push(cmd);
            }
            let build_deps = [
                "next",
                "vite",
                "nuxt",
                "astro",
                "@remix-run/dev",
                "@sveltejs/kit",
                "react-scripts",
                "webpack",
                "parcel",
            ];
            if has("build")
                && !(test && reaches(scripts, "test", "build"))
                && level != Level::Quick
                && (level == Level::Release
                    || result.is_empty()
                    || build_deps
                        .iter()
                        .any(|name| pkg.dependencies.contains(*name))
                    || BUILD.is_match(&scripts["build"])
                    || snapshot.files.contains("next.config.js")
                    || snapshot.files.contains("next.config.mjs"))
            {
                result.push("npm run build".into());
            }
        }
    }
    if snapshot.files.contains("pubspec.yaml") {
        if level == Level::Quick {
            result.push("dart analyze".into());
        } else {
            result.extend(["flutter analyze".into(), "flutter test".into()]);
        }
    }
    if snapshot.files.contains("pyproject.toml") || snapshot.files.contains("requirements.txt") {
        result.push("python -m pytest".into());
    }
    if snapshot.files.contains("go.mod") {
        result.push("go test ./...".into());
    }
    if snapshot.files.contains("Cargo.toml") {
        result.push("cargo test".into());
    }
    let mut seen = HashSet::new();
    result.retain(|command| seen.insert(command.clone()));
    result
}

fn command_is_operational(snapshot: &Snapshot, command: &str) -> bool {
    let name = if command == "npm test" {
        "test"
    } else if let Some(name) = command.strip_prefix("npm run ") {
        name
    } else {
        return false;
    };
    snapshot
        .packages
        .iter()
        .find(|pkg| pkg.dir == "." && pkg.ecosystem == "npm")
        .is_some_and(|pkg| operational(&pkg.scripts, name))
}

fn development_kind(kind: &str) -> bool {
    !NON_VALIDATION.contains(&kind)
}

fn prefer(unit: &Unit, level: Level) -> usize {
    let name = unit
        .id
        .strip_prefix(&unit.package)
        .and_then(|s| s.strip_prefix(':'))
        .unwrap_or_default()
        .to_lowercase();
    let ranked: &[&str] = match level {
        Level::Release => &[
            "test:all",
            "test",
            "check",
            "verify",
            "lint",
            "typecheck",
            "build",
        ],
        Level::Quick => &[
            "check:quick",
            "check",
            "verify",
            "lint",
            "typecheck",
            "format",
        ],
        Level::Standard => &["test", "check", "verify", "lint", "typecheck", "build"],
    };
    ranked
        .iter()
        .position(|s| *s == name)
        .unwrap_or_else(|| ranked.len() + name.split(':').count())
}

fn eligible_nested(kind: &str, level: Level) -> bool {
    match level {
        Level::Release => [
            "test",
            "lint",
            "typecheck",
            "build",
            "dead_code",
            "security",
            "verification",
        ]
        .contains(&kind),
        Level::Quick => ["lint", "typecheck", "format", "verification"].contains(&kind),
        Level::Standard => ["test", "lint", "typecheck", "build", "verification"].contains(&kind),
    }
}

fn units(
    snapshot: &Snapshot,
    catalog: &[Unit],
    level: Level,
    omitted: &mut BTreeSet<String>,
) -> (Vec<String>, Vec<Unit>) {
    let has_nested = snapshot.packages.iter().any(|pkg| pkg.dir != ".");
    let mut detected = vec![];
    let mut result = vec![];
    for (index, command) in root_checks(snapshot, level).into_iter().enumerate() {
        let matched = catalog
            .iter()
            .find(|unit| unit.cwd == "." && unit.command == command);
        if matched.is_some_and(|unit| unit.known_operational)
            || command_is_operational(snapshot, &command)
        {
            omitted.insert(command);
            continue;
        }
        detected.push(command.clone());
        if let Some(unit) = matched {
            result.push(unit.clone());
        } else {
            result.push(Unit {
                id: format!("detected:root:{index}"),
                package: String::new(),
                cwd: ".".into(),
                command,
                kind: if has_nested { "verification" } else { "other" },
                cost: 1,
                manifest: false,
                known_operational: false,
            });
        }
    }
    if !has_nested {
        return (detected, result);
    }

    let mut groups: Vec<(&str, &str, &Unit)> = vec![];
    for unit in catalog
        .iter()
        .filter(|unit| unit.cwd != "." && eligible_nested(unit.kind, level))
    {
        if unit.known_operational {
            omitted.insert(unit.id.clone());
            continue;
        }
        if let Some((_, _, choice)) = groups
            .iter_mut()
            .find(|(package, kind, _)| *package == unit.package && *kind == unit.kind)
        {
            let key = |unit: &Unit| {
                (
                    prefer(unit, level),
                    unit.command.len(),
                    unit.command.to_lowercase(),
                )
            };
            if key(unit) < key(choice) {
                *choice = unit;
            }
        } else {
            groups.push((&unit.package, unit.kind, unit));
        }
    }
    result.extend(groups.into_iter().map(|(_, _, unit)| unit.clone()));
    (detected, result)
}

fn focused(
    catalog: &[Unit],
    quick: &[Unit],
    scoped_ids: &[String],
    tests: &[String],
    omitted: &mut BTreeSet<String>,
) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut direct = vec![];
    for path in tests.iter().take(20) {
        let script = [".js", ".cjs", ".mjs"]
            .iter()
            .any(|suffix| path.to_ascii_lowercase().ends_with(suffix));
        if !script {
            continue;
        }
        if !path
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-/ ".contains(&c))
            || path.starts_with('-')
        {
            omitted.insert(format!("focused path: {path}"));
            continue;
        }
        let escaped = if path.contains(' ') {
            json!(path).to_string()
        } else {
            path.to_owned()
        };
        if seen.insert(path) {
            direct.push(format!("node {escaped}"));
        }
    }
    if !direct.is_empty() {
        return direct;
    }
    let mut candidates = vec![];
    let mut identities = HashSet::new();
    for unit in catalog
        .iter()
        .chain(quick)
        .filter(|unit| in_scope(unit, scoped_ids))
    {
        if unit.known_operational || !development_kind(unit.kind) {
            omitted.insert(unit.reference().to_owned());
            continue;
        }
        if identities.insert((&unit.id, &unit.cwd, &unit.command)) {
            candidates.push(unit);
        }
    }
    candidates.sort_by_key(|unit| unit.cost);
    candidates
        .iter()
        .find(|unit| unit.kind == "test")
        .or_else(|| {
            candidates
                .iter()
                .find(|unit| matches!(unit.kind, "typecheck" | "lint"))
        })
        .or_else(|| candidates.first())
        .map(|unit| vec![unit.reference().to_owned()])
        .unwrap_or_default()
}

fn in_scope(unit: &Unit, package_ids: &[String]) -> bool {
    package_ids.is_empty() || unit.package.is_empty() || package_ids.contains(&unit.package)
}

fn workflow_risk(files: &[String], ids: &[String], impacted: &[String], tests: &[String]) -> Value {
    static RELEASE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:\.github/workflows/|scripts/(?:release|package|electron-package)|release-manifest\.json|electron-builder|CHANGELOG\.md)").unwrap()
    });
    static CONTRACT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(?:types/|src/mcp/|skills/)").unwrap());
    static DEPENDENCY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|/)(?:package\.json|package-lock\.json|npm-shrinkwrap\.json|pnpm-lock\.yaml|yarn\.lock|bun\.lockb?|Cargo\.toml|Cargo\.lock|go\.mod|go\.sum|pyproject\.toml|requirements\.txt)$").unwrap()
    });
    static SECURITY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)(?:^|/)(?:auth|oauth|security|authorization|csp|permissions?|config)(?:/|\.|$)",
        )
        .unwrap()
    });

    let mut boundary = if ids.len() > 1 {
        "cross_package"
    } else if ids.len() == 1 {
        "package"
    } else if files.len() <= 1 {
        "file"
    } else {
        "repository"
    };
    let mut risk = if files.iter().all(|path| {
        [".md", ".txt", ".rst"]
            .iter()
            .any(|s| path.to_ascii_lowercase().ends_with(s))
    }) {
        0
    } else {
        1
    };
    let mut reasons = Vec::new();
    if files.iter().any(|path| RELEASE.is_match(path)) {
        boundary = "release";
        risk = 2;
        reasons.push("release or workflow surface changed");
    } else if files
        .iter()
        .any(|path| CONTRACT.is_match(path) || path.starts_with("src/tools/"))
    {
        boundary = "cross_package";
        risk = 2;
        reasons.push("shared contract or public runtime surface changed");
        if files.iter().any(|path| {
            path.to_ascii_lowercase()
                .ends_with("src/tools/outputschemas.js")
        }) {
            boundary = "repository";
        }
    }
    if files.iter().any(|path| DEPENDENCY.is_match(path)) {
        if boundary == "file" {
            boundary = if ids.len() == 1 {
                "package"
            } else {
                "repository"
            };
        }
        risk = 2;
        reasons.push("dependency manifest or lockfile changed");
    }
    if files.iter().any(|path| SECURITY.is_match(path)) {
        risk = 2;
        reasons.push("security or configuration surface changed");
    }
    if ids.len() > 1 && boundary != "release" {
        boundary = "cross_package";
        risk = 2;
        reasons.push("multiple packages are affected");
    }
    if impacted.len() >= 20 && boundary != "release" {
        risk = 2;
        reasons.push("structural impact reaches many repository files");
    } else if !tests.is_empty() && risk == 0 {
        risk = 1;
        reasons.push("structural impact reaches executable tests");
    }
    if boundary == "repository" && ids.len() == 1 {
        let location = ids[0].split_once(':').map_or("", |(_, dir)| dir);
        if location == "root"
            || files.iter().all(|path| {
                path.strip_prefix(location)
                    .is_some_and(|suffix| suffix.starts_with('/'))
            })
        {
            boundary = "package";
        }
    }
    if risk == 1 {
        reasons.push("behavior-changing source edit");
    }
    if risk == 0 {
        reasons.push(if files.is_empty() {
            "no task-owned mutation"
        } else {
            "documentation-only or low-risk file change"
        });
    }
    let risk_level = ["low", "medium", "high"][risk];
    json!({"boundary":{"level":boundary,"packageIds":ids,"changedFiles":files,"impactedPaths":impacted,"affectedTests":tests},
           "risk":{"level":risk_level,"reasons":reasons}})
}

fn utf16_sort(paths: &mut [String]) {
    paths.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
}

/// Rust planning fixture. Inputs are preview metadata, not permission, trusted
/// execution evidence, or authority to make a persisted validation plan.
pub fn preview(input: &Value) -> Result<Value, &'static str> {
    let obj = input
        .as_object()
        .filter(|o| {
            o.keys().all(|key| {
                [
                    "files",
                    "changedFiles",
                    "affectedTests",
                    "impactedPaths",
                    "release",
                ]
                .contains(&key.as_str())
            })
        })
        .ok_or("Unexpected validation preview field.")?;
    let release = match obj.get("release") {
        None => false,
        Some(Value::Bool(b)) => *b,
        _ => return Err("Expected a Boolean release flag."),
    };
    let snapshot = Snapshot::parse(obj.get("files"))?;
    let mut changed = path_list(obj.get("changedFiles"))?;
    let tests = path_list(obj.get("affectedTests"))?;
    let impact = path_list(obj.get("impactedPaths"))?;
    utf16_sort(&mut changed);
    let mut normalized_tests = tests.clone();
    utf16_sort(&mut normalized_tests);
    let mut normalized_impact = impact;
    utf16_sort(&mut normalized_impact);
    normalized_impact.truncate(200);
    let mut ids = vec![];
    for package in changed.iter().filter_map(|path| snapshot.package_for(path)) {
        if !ids.contains(&package.id) {
            ids.push(package.id.clone());
        }
    }
    let risk = workflow_risk(&changed, &ids, &normalized_impact, &normalized_tests);
    let boundary = risk["boundary"]["level"].as_str().unwrap_or_default();
    let recommendation = if release || boundary == "release" {
        "release"
    } else if matches!(boundary, "repository" | "cross_package")
        || (risk["risk"]["level"] == "high" && normalized_tests.is_empty())
    {
        "standard"
    } else {
        "focused"
    };
    let catalog = catalog(&snapshot);
    let mut checks = serde_json::Map::new();
    let mut detected = serde_json::Map::new();
    let mut omitted = BTreeSet::new();
    for level in [Level::Quick, Level::Standard, Level::Release] {
        let (commands, units) = units(&snapshot, &catalog, level, &mut omitted);
        if level == Level::Quick {
            checks.insert(
                "focused".into(),
                json!(focused(&catalog, &units, &ids, &tests, &mut omitted)),
            );
        }
        checks.insert(
            level.key().into(),
            json!(
                units
                    .iter()
                    .filter(|unit| level == Level::Release || in_scope(unit, &ids))
                    .map(Unit::reference)
                    .collect::<Vec<_>>()
            ),
        );
        detected.insert(level.key().into(), json!(commands));
    }
    let mut requested = changed
        .iter()
        .chain(&normalized_tests)
        .chain(&normalized_impact)
        .cloned()
        .collect::<Vec<_>>();
    utf16_sort(&mut requested);
    requested.dedup();
    Ok(json!({
        "ok":true,"checks":checks,"detectedCommands":detected,"recommended":recommendation,
        "classification":risk,"requestedScope":requested,"omittedKnownOperationalChecks":omitted,
        "executionAllowed":false,"requiresFreshRepositoryEvidence":true,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn script_reference_cycles_are_bounded_and_known_operational_hooks_are_not_checks() {
        let input = json!({"files":[{"path":"package.json","text":r#"{"scripts":{"check":"npm run loop","loop":"npm run check","test":"npm run spec","spec":"node fixture.js","prespec":"npm run clean","clean":"node fixture.js"}}"#}]});
        let result = preview(&input).unwrap();
        assert_eq!(result["checks"]["standard"], json!(["npm:root:check"]));
        assert_eq!(result["checks"]["focused"], json!(["npm:root:check"]));
        assert!(
            !result["omittedKnownOperationalChecks"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert_eq!(result["executionAllowed"], false);
    }
}
