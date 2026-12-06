//! Static starting-point hints for exact selected grant names. This is the
//! name/declared-entry subset of Rel.AI 1.3.0 architecture, not a graph/index.
use crate::source_metadata_preview;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const NAME: &str = "relai_preview_architecture_scope";
pub(crate) const MAX_MANIFEST_BYTES: u64 = 16 * 1024;
const MAX_PATH_BYTES: usize = 240;
const MAX_PATHS: usize = 12;
const MAX_RESPONSE_BYTES: usize = 16 * 1024;
const MANIFESTS: [&str; 2] = ["package.json", "electron/package.json"];
const REFUSED: &str = "Static architecture denied or selected grant names are invalid.";

pub(crate) fn tool() -> Value {
    json!({"name":NAME,
        "description":"Group exact selected granted filenames and list static entry-point hints. Optionally reads only the selected bounded package.json or electron/package.json. Does not read source or infer a dependency graph, runtime entry point, or commands.",
        "inputSchema":{"type":"object","additionalProperties":false,"required":["workspace","paths"],
            "properties":{
                "workspace":{"type":"string"},
                "paths":{"type":"array","minItems":1,"maxItems":MAX_PATHS,"uniqueItems":true,
                    "items":{"type":"string","minLength":1,"maxLength":MAX_PATH_BYTES}},
                "manifests":{"type":"array","maxItems":MANIFESTS.len(),"uniqueItems":true,
                    "items":{"type":"string","enum":MANIFESTS}}
            }},
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}})
}

fn ordinary(path: &str) -> bool {
    if path.is_empty()
        || path.len() > MAX_PATH_BYTES
        || path.contains(['\\', ':'])
        || path.chars().any(|ch| {
            ch.is_control()
                || matches!(ch,'\u{061c}'|'\u{200e}'|'\u{200f}'
            |'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
    {
        return false;
    }
    let name = path.to_ascii_lowercase();
    let leaf = name.rsplit('/').next().unwrap_or_default();
    !name.split('/').any(|part| {
        matches!(
            part,
            "" | "."
                | ".."
                | ".git"
                | ".ssh"
                | ".aws"
                | ".azure"
                | ".kube"
                | "secret"
                | "secrets"
                | "credential"
                | "credentials"
        )
    }) && !name.contains("gcloud/credentials")
        && !matches!(
            leaf,
            ".env" | "id_rsa" | "id_ed25519" | ".npmrc" | ".pypirc" | ".netrc" | "kubeconfig"
        )
        && ![
            ".env.",
            ".env-",
            "secret.",
            "secrets.",
            "credential.",
            "credentials.",
        ]
        .iter()
        .any(|prefix| leaf.starts_with(prefix))
        && ![".pem", ".key", ".p12", ".pfx"]
            .iter()
            .any(|suffix| leaf.ends_with(suffix))
        && !(leaf.ends_with(".json")
            && (leaf.starts_with("firebase-adminsdk") || leaf.starts_with("service-account")))
}

fn module_group(path: &str) -> String {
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

#[derive(Default)]
struct Module<'a> {
    file_count: usize,
    test_count: usize,
    languages: BTreeMap<&'a str, usize>,
}

fn decoded_manifest(bytes: &[u8]) -> Option<Value> {
    if bytes.len() as u64 > MAX_MANIFEST_BYTES || bytes.contains(&0) {
        return None;
    }
    serde_json::from_slice::<Value>(bytes)
        .ok()
        .filter(Value::is_object)
}

fn declared_entries<'a>(
    document: &Value,
    manifest: &str,
    selection: &BTreeSet<&'a str>,
    evidence: &mut BTreeSet<&'a str>,
) {
    let mut insert = |value: &Value| {
        let Some(raw) = value.as_str().map(str::trim) else {
            return;
        };
        let relative = raw.strip_prefix("./").unwrap_or(raw);
        if relative.contains('*') || !ordinary(relative) {
            return;
        }
        // No resolver, parent navigation, filesystem probe or execution.
        // A declaration is useful only if it names an already selected file.
        if manifest == "electron/package.json" {
            let full = format!("electron/{relative}");
            if let Some(&exact) = selection.get(full.as_str()) {
                evidence.insert(exact);
            }
        } else if let Some(&exact) = selection.get(relative) {
            evidence.insert(exact);
        }
    };
    for key in ["main", "module", "browser"] {
        insert(&document[key]);
    }
    if let Some(bin) = document["bin"].as_object() {
        for value in bin.values() {
            insert(value);
        }
    }
    // Do not interpret scripts, package names, env, exports or arbitrary keys.
}

struct Entry<'a> {
    path: &'a str,
    language: &'a str,
    score: i16,
    reasons: Vec<&'static str>,
}

fn entry<'a>(path: &'a str, language: &'a str, is_test: bool, declared: bool) -> Option<Entry<'a>> {
    if !matches!(
        language,
        "javascript"
            | "typescript"
            | "tsx"
            | "python"
            | "go"
            | "rust"
            | "java"
            | "kotlin"
            | "csharp"
            | "c"
            | "cpp"
            | "ruby"
            | "php"
            | "dart"
            | "swift"
    ) {
        return None;
    }
    let (parent, leaf) = path
        .rsplit_once('/')
        .map_or((None, path), |(parent, leaf)| (Some(parent), leaf));
    let basename = leaf
        .rsplit_once('.')
        .filter(|(_, extension)| !extension.is_empty())
        .map_or(leaf, |(base, _)| base)
        .to_lowercase();
    let mut score = 0;
    let mut reasons = Vec::with_capacity(4);
    if declared {
        score += 20;
        reasons.push("package-entry");
    }
    let hint = match basename.as_str() {
        "main" => (8, "entry-name:main"),
        "server" => (8, "entry-name:server"),
        "cli" => (8, "entry-name:cli"),
        "worker" => (8, "entry-name:worker"),
        "bootstrap" => (8, "entry-name:bootstrap"),
        "start" => (8, "entry-name:start"),
        "app" => (5, "entry-name:app"),
        "index" => (2, "entry-name:index"),
        _ => (0, ""),
    };
    if hint.0 > 0 {
        score += hint.0;
        reasons.push(hint.1);
    }
    if let Some(parent) = parent {
        if matches!(
            parent.split('/').next(),
            Some("bin" | "cmd" | "script" | "scripts" | "electron")
        ) {
            score += 2;
            reasons.push("entry-directory");
        }
    } else {
        score += 3;
        reasons.push("repository-root");
    }
    if is_test {
        score -= 12;
    }
    (score > 0).then_some(Entry {
        path,
        language,
        score,
        reasons,
    })
}

pub(crate) fn call(
    args: &Map<String, Value>,
    workspace: &str,
    granted: &BTreeSet<String>,
    mut read_manifest: impl FnMut(&str) -> Result<Vec<u8>, &'static str>,
) -> Result<Value, &'static str> {
    if args
        .keys()
        .any(|k| !matches!(k.as_str(), "workspace" | "paths" | "manifests"))
        || args.get("workspace").and_then(Value::as_str) != Some(workspace)
        || workspace.is_empty()
        || workspace.len() > MAX_PATH_BYTES
        || workspace.chars().any(char::is_control)
    {
        return Err(REFUSED);
    }
    let paths = args
        .get("paths")
        .and_then(Value::as_array)
        .filter(|rows| (1..=MAX_PATHS).contains(&rows.len()))
        .ok_or(REFUSED)?;
    let mut selected = BTreeSet::new();
    for path in paths {
        let p = path
            .as_str()
            .filter(|p| granted.contains(*p) && ordinary(p))
            .ok_or(REFUSED)?;
        if !selected.insert(p) {
            return Err(REFUSED);
        }
    }
    let mut manifests = BTreeSet::new();
    if let Some(requested) = args.get("manifests") {
        for file in requested
            .as_array()
            .filter(|rows| rows.len() <= MANIFESTS.len())
            .ok_or(REFUSED)?
        {
            let declared = file
                .as_str()
                .filter(|n| MANIFESTS.contains(n) && granted.contains(*n))
                .ok_or(REFUSED)?;
            if !manifests.insert(declared) {
                return Err(REFUSED);
            }
        }
    }
    let catalog = source_metadata_preview::preview(&json!({"paths":paths})).map_err(|_| REFUSED)?;
    let rows = catalog["classifications"]
        .as_array()
        .filter(|rows| rows.len() == paths.len())
        .ok_or(REFUSED)?;
    let mut used = Vec::new();
    let mut unavailable = Vec::new();
    let mut hints = BTreeSet::new();
    for name in manifests {
        if let Some(manifest) = read_manifest(name)
            .ok()
            .and_then(|bytes| decoded_manifest(&bytes))
        {
            declared_entries(&manifest, name, &selected, &mut hints);
            used.push(name);
        } else {
            unavailable.push(name);
        }
    }

    let mut modules = BTreeMap::<String, Module>::new();
    let mut entries = Vec::new();
    for value in rows {
        let path = value["path"]
            .as_str()
            .filter(|n| selected.contains(n))
            .ok_or(REFUSED)?;
        let language = value["language"].as_str().ok_or(REFUSED)?;
        let test = value["test"].as_bool().ok_or(REFUSED)?;
        let module = modules.entry(module_group(path)).or_default();
        module.file_count += 1;
        module.test_count += usize::from(test);
        *module.languages.entry(language).or_default() += 1;
        if let Some(hint) = entry(path, language, test, hints.contains(path)) {
            entries.push(hint);
        }
    }
    let mut modules: Vec<_> = modules.into_iter().collect();
    modules.sort_unstable_by(|(a, left), (b, right)| {
        right
            .file_count
            .cmp(&left.file_count)
            .then_with(|| a.cmp(b))
    });
    entries.sort_unstable_by(|a, b| b.score.cmp(&a.score).then_with(|| a.path.cmp(b.path)));
    let modules: Vec<_> = modules
        .into_iter()
        .map(|(name, module)| {
            json!({"name":name,"fileCount":module.file_count,
        "testFileCount":module.test_count,"languages":module.languages})
        })
        .collect();
    let entries: Vec<_> = entries
        .into_iter()
        .map(|row| {
            json!({"path":row.path,"language":row.language,
        "score":row.score,"reasons":row.reasons})
        })
        .collect();
    let response = json!({
        "content":[{"type":"text","text":"Static starting points for the selected granted filenames only. No code or dependency graph was inspected."}],
        "isError":false,"structuredContent":{"ok":true,"workspace":workspace,"scope":"explicitSelectedGrantNames",
            "strategy":"static-architecture-hints","selectedFileCount":selected.len(),
            "moduleGroups":modules,"entryPointHints":entries,
            "manifestsUsed":used,"manifestsUnavailable":unavailable,
            "sourceFilesOpened":false,"sourceExistenceVerified":false,"dependencyGraphAnalyzed":false,
            "runtimeEntryPointsVerified":false,"completeRepositoryEvidence":false}
    });
    if serde_json::to_vec(&response).map_err(|_| REFUSED)?.len() > MAX_RESPONSE_BYTES {
        return Err(REFUSED);
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_scope_admitted_before_any_callback() {
        let granted = BTreeSet::from(["src/a.ts".into(), "package.json".into(), ".env".into()]);
        for request in [
            json!({"workspace":"w","paths":["src/a.ts","src/missing.ts"],"manifests":["package.json"]}),
            json!({"workspace":"w","paths":["src/a.ts",".env"],"manifests":["package.json"]}),
            json!({"workspace":"w","paths":["src/a.ts"],"manifests":["package.json","electron/package.json"]}),
            json!({"workspace":"w","paths":["src/a.ts"],"manifests":["package.json","package.json"]}),
        ] {
            assert_eq!(
                call(request.as_object().unwrap(), "w", &granted, |_| panic!(
                    "refuse before read"
                )),
                Err(REFUSED)
            );
        }
    }

    #[test]
    fn only_declared_selected_files_elevate_name_only_score() {
        let args = json!({"workspace":"w","paths":["src/a.ts","src/a.test.ts","electron/view.js","src/hidden.rs"],
            "manifests":["package.json","electron/package.json"]});
        let granted = BTreeSet::from([
            "src/a.ts".into(),
            "src/a.test.ts".into(),
            "src/hidden.rs".into(),
            "electron/view.js".into(),
            "package.json".into(),
            "electron/package.json".into(),
            "src/not-selected.ts".into(),
        ]);
        let output=call(args.as_object().unwrap(),"w",&granted,|p| Ok(match p {
            "package.json"=> br#"{"main":"./src/a.ts","module":"src/not-selected.ts","scripts":{"start":"node src/hidden.rs"}}"#.to_vec(),
            "electron/package.json"=>br#"{"bin":{"display":"./view.js","escape":"../src/hidden.rs"}}"#.to_vec(),
            _=>panic!("read outside fixed manifest grant"),
        })).unwrap();
        let facts = &output["structuredContent"];
        assert_eq!(
            facts["entryPointHints"],
            json!([
                {"path":"electron/view.js","language":"javascript","score":22,"reasons":["package-entry","entry-directory"]},
                {"path":"src/a.ts","language":"typescript","score":20,"reasons":["package-entry"]}
            ])
        );
        assert_eq!(facts["moduleGroups"][0]["testFileCount"], 1);
        assert_eq!(facts["dependencyGraphAnalyzed"], false);
        assert!(!output.to_string().contains("src/not-selected.ts"));
        assert!(!output.to_string().contains("node src"));
    }

    #[test]
    fn missing_or_unread_manifests_are_never_guessed() {
        let without = json!({"workspace":"w","paths":["index.ts"]});
        let with = json!({"workspace":"w","paths":["index.ts"],"manifests":["package.json"]});
        let granted = BTreeSet::from(["index.ts".into(), "package.json".into()]);
        let no_read = call(without.as_object().unwrap(), "w", &granted, |_| {
            panic!("not requested")
        })
        .unwrap();
        for bytes in [
            b"not JSON".to_vec(),
            vec![b'x'; MAX_MANIFEST_BYTES as usize + 1],
            b"[]".to_vec(),
        ] {
            let result = call(with.as_object().unwrap(), "w", &granted, |_| {
                Ok(bytes.clone())
            })
            .unwrap();
            assert_eq!(
                result["structuredContent"]["manifestsUnavailable"],
                json!(["package.json"])
            );
            assert_eq!(
                result["structuredContent"]["entryPointHints"],
                no_read["structuredContent"]["entryPointHints"]
            );
        }
    }
}
