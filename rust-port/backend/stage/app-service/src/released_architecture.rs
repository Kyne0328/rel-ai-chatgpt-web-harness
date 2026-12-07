//! The tagged architecture bootstrap's filename-derived module and entry hints,
//! limited to a small already-authorized ordinary file set. This is not a graph.
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const ACTION: &str = "architecture";
pub(crate) const NAME: &str = "relai_inspect";
const MAX_FILES: usize = 12;
const MAX_RESULTS: usize = 200;
const MAX_PATH_BYTES: usize = 160;
const REFUSED: &str = "Scoped architecture unavailable. A small exact ordinary source-file grant with a verifiable filename entry hint is required.";

pub(crate) fn tool() -> Value {
    json!({"name":NAME,"title":"Inspect Code Relationships",
        "description":"architecture: list filename-based module groups and likely starting-file hints for the exact existing granted source files. Does not inspect source text, manifests, dependencies, commands, or runtime entry points.",
        "inputSchema":{"type":"object","required":["workspace","action"],"additionalProperties":false,
            "properties":{"workspace":{"type":"string"},"action":{"type":"string","enum":[ACTION]},
                "maxResults":{"type":"number","minimum":1,"maximum":MAX_RESULTS}}},
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}})
}

fn language(path: &str) -> Option<&'static str> {
    Some(match path.rsplit_once('.')?.1 {
        "rs" => "rust",
        "py" | "pyi" => "python",
        "go" => "go",
        "js" | "jsx" | "mjs" | "cjs" => "javascript",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "tsx",
        _ => return None,
    })
}

fn leaf(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or_default()
}

fn eligible_path(path: &str) -> bool {
    path.len() <= MAX_PATH_BYTES
        && crate::released_read::ordinary(path)
        && path.split('/').all(|part| {
            let lower = part.to_ascii_lowercase();
            part.as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
                && !matches!(
                    lower.as_str(),
                    "node_modules" | "dist" | "target" | "vendor" | "coverage" | "build"
                )
                && !lower.split(['.', '_', '-']).any(|p| {
                    matches!(
                        p,
                        "token"
                            | "tokens"
                            | "secret"
                            | "secrets"
                            | "credential"
                            | "credentials"
                            | "keychain"
                    )
                })
        })
        && language(leaf(path)).is_some()
}

fn eligible_inventory(paths: &BTreeSet<String>) -> bool {
    (2..=MAX_FILES).contains(&paths.len()) && paths.iter().all(|path| eligible_path(path))
}

pub(crate) fn advertises(paths: &BTreeSet<String>) -> bool {
    eligible_inventory(paths) && paths.iter().any(|path| hint(path, test(path)).is_some())
}

fn test(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower
        .split('/')
        .any(|part| matches!(part, "test" | "tests" | "__tests__"))
        || leaf(&lower)
            .split(['.', '_', '-'])
            .any(|word| matches!(word, "test" | "spec"))
}

// 1.3.0 src/repository/intelligence/architecture.js: moduleForPath.
pub(crate) fn module_name(path: &str) -> String {
    let mut parts = path.split('/');
    let first = parts.next().unwrap_or_default();
    let Some(second) = parts.next() else {
        return "(root)".into();
    };
    if matches!(first, "packages" | "apps" | "services" | "modules" | "libs") {
        return format!("{first}/{second}");
    }
    if first == "src"
        && let Some(third) = parts.next()
    {
        return if second == "repository" {
            format!("src/repository/{third}")
        } else {
            format!("src/{second}")
        };
    }
    first.into()
}

// 1.3.0 rankEntryPoints static name/directory reasons only. Omitted manifest
// and graph signals are not represented as zero incoming or outgoing edges.
fn hint(path: &str, is_test: bool) -> Option<(i16, Vec<&'static str>)> {
    let base = leaf(path).rsplit_once('.')?.0.to_ascii_lowercase();
    let (mut score, reason) = match base.as_str() {
        "main" => (8, Some("entry-name:main")),
        "server" => (8, Some("entry-name:server")),
        "cli" => (8, Some("entry-name:cli")),
        "worker" => (8, Some("entry-name:worker")),
        "bootstrap" => (8, Some("entry-name:bootstrap")),
        "start" => (8, Some("entry-name:start")),
        "app" => (5, Some("entry-name:app")),
        "index" => (2, Some("entry-name:index")),
        _ => (0, None),
    };
    let mut reasons = reason.into_iter().collect::<Vec<_>>();
    match path.split_once('/') {
        None => {
            score += 3;
            reasons.push("repository-root");
        }
        Some(("bin" | "cmd" | "script" | "scripts" | "electron", _)) => {
            score += 2;
            reasons.push("entry-directory");
        }
        _ => {}
    }
    if is_test {
        score -= 12;
    }
    (score > 0).then_some((score, reasons))
}

// Architecture's tagged tie breakers use localeCompare on the whole label,
// not a depth-first directory traversal. This only compares already-admitted
// ASCII labels (letters, digits, and _ - . /) plus the synthetic (root)
// bucket; it does not normalize paths.
fn display_order(left: &str, right: &str) -> std::cmp::Ordering {
    fn primary(byte: u8) -> u8 {
        match byte {
            b'_' => 0,
            b'-' => 1,
            b'.' => 2,
            b'(' => 3, // Beginning of the synthetic (root) bucket.
            b'/' => 4,
            other => other.to_ascii_lowercase(),
        }
    }
    left.bytes()
        .map(primary)
        .cmp(right.bytes().map(primary))
        .then_with(|| right.cmp(left))
}

#[derive(Default)]
struct Group {
    files: usize,
    tests: usize,
    languages: BTreeMap<&'static str, usize>,
}

pub(crate) fn call(
    args: &Map<String, Value>,
    workspace: &str,
    paths: &BTreeSet<String>,
    mut exists: impl FnMut(&str) -> bool,
) -> Result<Value, &'static str> {
    if args
        .keys()
        .any(|k| !matches!(k.as_str(), "workspace" | "action" | "maxResults"))
        || args.get("workspace").and_then(Value::as_str) != Some(workspace)
        || args.get("action").and_then(Value::as_str) != Some(ACTION)
        || !advertises(paths)
    {
        return Err(REFUSED);
    }
    let max_results = match args.get("maxResults") {
        None => MAX_RESULTS,
        Some(value) => value
            .as_f64()
            .filter(|n| (1.0..=MAX_RESULTS as f64).contains(n))
            .ok_or(REFUSED)?
            .floor() as usize,
    };
    // Fully admit the shape before touching a descriptor; fail closed if any
    // member is no longer a readable stable ordinary file. Read zero bytes.
    if !paths.iter().all(|path| exists(path)) {
        return Err(REFUSED);
    }

    let mut modules = BTreeMap::<String, Group>::new();
    let mut hints = Vec::new();
    for path in paths {
        let lang = language(leaf(path)).ok_or(REFUSED)?;
        let test = test(path);
        let group = modules.entry(module_name(path)).or_default();
        group.files += 1;
        group.tests += usize::from(test);
        *group.languages.entry(lang).or_default() += 1;
        if let Some((score, reasons)) = hint(path, test) {
            hints.push((score, path, lang, reasons));
        }
    }
    let mut modules = modules.into_iter().collect::<Vec<_>>();
    modules.sort_by(|(a_name, a), (b_name, b)| {
        b.files
            .cmp(&a.files)
            .then_with(|| display_order(a_name, b_name))
    });
    hints.sort_by(|(a_score, a_path, _, _), (b_score, b_path, _, _)| {
        b_score
            .cmp(a_score)
            .then_with(|| display_order(a_path, b_path))
    });
    let scope_truncated = hints.len() > max_results || modules.len() > max_results;
    let modules = modules.into_iter().take(max_results).map(|(name, group)| {
        json!({"name":name,"fileCount":group.files,"testFileCount":group.tests,"languages":group.languages})
    }).collect::<Vec<_>>();
    let entry_points = hints.into_iter().take(max_results).map(|(score, path, language, reasons)| {
        json!({"path":path,"language":language,"score":score,"reasons":reasons})
    }).collect::<Vec<_>>();
    Ok(json!({
        "isError":false,
        "content":[{"type":"text","text":"Filename-based starting points for the exact granted files only. No source bytes, manifests, or dependency graph were read."}],
        "structuredContent":{
            "ok":true,"workspace":workspace,"action":ACTION,
            "architecture":{"strategy":"granted-filename-hints","coverage":"explicitFileGrant",
                "verifiedFileCount":paths.len(),"sourceBytesRead":false,"manifestsInspected":false,
                "graphAnalyzed":false,"runtimeEntryPointsVerified":false,"completeRepositoryEvidence":false,
                "scopeResultsTruncated":scope_truncated},
            "modules":modules,"entryPoints":entry_points,
            "next":"Treat these as filename-based starting hints, not verified runtime entry points."
        }
    }))
}

pub(crate) const DIAGNOSTICS_ACTION: &str = "diagnostics";

pub(crate) fn advertises_diagnostics(paths: &BTreeSet<String>) -> bool {
    // An inventory does not require a filename that looks like an entry point.
    eligible_inventory(paths)
        && paths
            .iter()
            .filter_map(|path| language(leaf(path)))
            .collect::<BTreeSet<_>>()
            .len()
            >= 2
}

pub(crate) fn augment_diagnostics_tool(scoped: Option<Value>) -> Value {
    const NOTE: &str = "Diagnostics: for an exact mixed-language source-file grant, report verified filename language counts only; manifests, command readiness and language servers are not probed.";
    let diagnostics = json!({
        "type":"object","additionalProperties":false,
        "required":["workspace","action"],
        "properties":{"workspace":{"type":"string"},
                      "action":{"type":"string","const":DIAGNOSTICS_ACTION}}
    });
    let Some(mut tool) = scoped else {
        let mut tool = tool();
        tool["description"] = json!(NOTE);
        tool["inputSchema"] = diagnostics;
        tool["inputSchema"]["properties"]["action"]["enum"] = json!([DIAGNOSTICS_ACTION]);
        return tool;
    };
    let base = tool["inputSchema"].clone();
    let mut fields = base["properties"].clone();
    if let Some(actions) = fields["action"]["enum"].as_array_mut() {
        actions.push(json!(DIAGNOSTICS_ACTION));
    }
    tool["inputSchema"] = json!({
        "type":"object","additionalProperties":false,"required":["workspace","action"],
        "properties":fields,"oneOf":[base,diagnostics]
    });
    tool["description"] = json!(format!(
        "{} {NOTE}",
        tool["description"].as_str().unwrap_or_default()
    ));
    tool
}

pub(crate) fn diagnostics(
    args: &Map<String, Value>,
    workspace: &str,
    paths: &BTreeSet<String>,
    mut exists: impl FnMut(&str) -> bool,
) -> Result<Value, &'static str> {
    const NOT_AVAILABLE: &str = "Scoped diagnostics only report a language inventory for the current exact ordinary source-file grant.";
    if args.len() != 2
        || args.get("workspace").and_then(Value::as_str) != Some(workspace)
        || args.get("action").and_then(Value::as_str) != Some(DIAGNOSTICS_ACTION)
        || !advertises_diagnostics(paths)
    {
        return Err(NOT_AVAILABLE);
    }
    let mut languages = BTreeMap::<&'static str, usize>::new();
    for path in paths {
        if !exists(path) {
            return Err(NOT_AVAILABLE);
        }
        let lang = language(leaf(path)).ok_or(NOT_AVAILABLE)?;
        *languages.entry(lang).or_default() += 1;
    }
    let explanation = "Languages are inferred from the exact granted file names. Diagnostic commands and language servers were not checked or run.";
    Ok(json!({
        "isError":false,
        "content":[{"type":"text","text":explanation}],
        "structuredContent":{
            "ok":true,"workspace":workspace,"action":DIAGNOSTICS_ACTION,
            "languages":languages,"diagnosticsExecuted":false,
            "readiness":{"coverage":"explicitFileGrant","verifiedFileCount":paths.len(),
                "sourceBytesRead":false,"manifestsInspected":false,
                "diagnosticCommandsInspected":false,"languageServersProbed":false,
                "completeRepositoryEvidence":false},
            "next":explanation
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn set(paths: &[&str]) -> BTreeSet<String> {
        paths.iter().map(ToString::to_string).collect()
    }
    #[test]
    fn display_ties_compare_the_whole_label_before_case() {
        let mut labels = [
            "apps/Beta/main.rs",
            "apps/beta2/main.ts",
            "apps/beta/main.rs",
            "apps/beta-kit/main.py",
            "apps/beta_kit/main.js",
            "apps/beta.kit/main.go",
            "(root)",
        ];
        labels.sort_by(|a, b| display_order(a, b));
        assert_eq!(
            labels,
            [
                "(root)",
                "apps/beta_kit/main.js",
                "apps/beta-kit/main.py",
                "apps/beta.kit/main.go",
                "apps/beta/main.rs",
                "apps/Beta/main.rs",
                "apps/beta2/main.ts"
            ]
        );
        assert!(display_order("Apps/beta", "apps/zoo").is_lt());
    }

    #[test]
    fn reason_order_and_limits_apply_only_to_verified_members() {
        let paths = set(&[
            "lib.rs",
            "src/main.rs",
            "tests/worker.py",
            "bin/cli.ts",
            "packages/ui/index.js",
        ]);
        let req = json!({"action":ACTION,"workspace":"owned","maxResults":2.8});
        let r = call(req.as_object().unwrap(), "owned", &paths, |_| true).unwrap();
        let r = &r["structuredContent"];
        assert_eq!(r["architecture"]["scopeResultsTruncated"], true);
        assert_eq!(
            r["entryPoints"],
            json!([
            {"path":"bin/cli.ts","language":"typescript","score":10,"reasons":["entry-name:cli","entry-directory"]},
            {"path":"src/main.rs","language":"rust","score":8,"reasons":["entry-name:main"]}])
        );
        assert_eq!(r["modules"].as_array().unwrap().len(), 2);
        assert!(r.get("relationshipTypes").is_none());
    }

    #[test]
    fn scope_and_args_are_validated_before_metadata_and_missing_is_not_empty() {
        let paths = set(&["src/main.rs", "src/helper.rs"]);
        for req in [
            json!({"action":ACTION,"workspace":"other"}),
            json!({"action":ACTION,"workspace":"owned","path":"src/main.rs"}),
            json!({"action":ACTION,"workspace":"owned","maxResults":0.9}),
            json!({"action":ACTION,"workspace":"owned","maxResults":"2"}),
        ] {
            assert_eq!(
                call(req.as_object().unwrap(), "owned", &paths, |_| panic!(
                    "not admitted"
                )),
                Err(REFUSED)
            );
        }
        let req = json!({"action":ACTION,"workspace":"owned"});
        assert_eq!(
            call(req.as_object().unwrap(), "owned", &paths, |p| p
                == "src/main.rs"),
            Err(REFUSED)
        );
        for inputs in [
            set(&["main.rs"]),
            set(&["main.rs", "package.json"]),
            set(&["src/main.rs", "src/token.ts"]),
            set(&["main.rs", "vendor/pkg/main.go"]),
        ] {
            assert!(!advertises(&inputs));
        }
    }

    #[test]
    fn diagnostics_report_held_language_counts_and_unknown_command_readiness() {
        let paths = set(&[
            "src/main.rs",
            "src/util.rs",
            "scripts/cli.py",
            "ui/index.ts",
        ]);
        let args = json!({"workspace":"owned","action":DIAGNOSTICS_ACTION});
        let mut observed = BTreeSet::new();
        let result = diagnostics(args.as_object().unwrap(), "owned", &paths, |p| {
            observed.insert(p.to_owned())
        })
        .unwrap();
        assert_eq!(observed, paths);
        let r = &result["structuredContent"];
        assert_eq!(r["languages"], json!({"python":1,"rust":2,"typescript":1}));
        assert_eq!(r["diagnosticsExecuted"], false);
        assert_eq!(r["readiness"]["completeRepositoryEvidence"], false);
        for field in [
            "diagnosticCommands",
            "diagnostics",
            "validationCommands",
            "languageServers",
        ] {
            assert!(r.get(field).is_none());
        }
    }

    #[test]
    fn diagnostics_refuse_targeted_controls_and_incomplete_observation() {
        let paths = set(&["src/main.rs", "src/util.py"]);
        let args = json!({"workspace":"owned","action":DIAGNOSTICS_ACTION});
        for extra in ["path", "refresh", "command", "work_id"] {
            let mut invalid = args.clone();
            invalid[extra] = json!(true);
            assert!(
                diagnostics(invalid.as_object().unwrap(), "owned", &paths, |_| panic!(
                    "unadmitted request must not inspect label"
                ))
                .is_err()
            );
        }
        assert!(
            diagnostics(args.as_object().unwrap(), "owned", &paths, |path| path
                == "src/main.rs")
            .is_err()
        );
        let mixed = set(&["src/main.rs", "package.json"]);
        assert!(
            diagnostics(args.as_object().unwrap(), "owned", &mixed, |_| panic!(
                "mixed"
            ))
            .is_err()
        );
    }
}
