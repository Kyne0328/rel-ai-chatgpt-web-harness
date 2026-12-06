//! Syntax-only symbol lookup under the same pinned-root exact startup grant.
//! No dynamic source input, repository scans, persistent index, or execution.
use crate::{
    inspect_read::rust_path,
    symbol_preview::{
        MAX_ALL_SOURCES, MAX_RESULTS, MAX_SOURCE, Source, SymbolFacts, bounded, lookup, query,
    },
};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

pub(crate) const NAME: &str = "relai_preview_rust_symbol";
const REFUSED: &str = "Rust symbol lookup denied or complete granted evidence unavailable.";
const MAX_FILES: usize = 3;

pub(crate) fn tool() -> Value {
    json!({
        "name":NAME,
        "description":"Find Rust declarations and syntactic call sites by name in one to three explicitly granted files. Returns no source text and does not resolve references or scan the workspace.",
        "inputSchema":{
            "type":"object","required":["workspace","paths","symbol"],"additionalProperties":false,
            "properties":{
                "workspace":{"type":"string"},
                "paths":{"type":"array","minItems":1,"maxItems":MAX_FILES,"uniqueItems":true,"items":{"type":"string","maxLength":240}},
                "symbol":{"type":"string","minLength":1,"maxLength":128},
                "maxResults":{"type":"integer","minimum":1,"maximum":MAX_RESULTS,"default":16}
            }
        },
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
    })
}

fn test_path(path: &str) -> bool {
    // Mirrors the release's test-path labels for Rust files. This does not
    // imply that a build tool has collected or executed any of the tests.
    let lower = path.to_ascii_lowercase();
    let mut components = lower.rsplit('/');
    let leaf = components.next().unwrap_or_default();
    components.any(|dir| matches!(dir, "test" | "tests" | "__tests__"))
        || leaf
            .split(['.', '_', '-'])
            .any(|word| matches!(word, "test" | "spec"))
}

pub(crate) fn call(
    args: &Map<String, Value>,
    workspace: &str,
    granted: &BTreeSet<String>,
    mut read_granted: impl FnMut(&str) -> Result<Vec<u8>, &'static str>,
) -> Result<Value, &'static str> {
    if args.keys().any(|key| {
        !matches!(
            key.as_str(),
            "workspace" | "paths" | "symbol" | "maxResults"
        )
    }) || args.get("workspace").and_then(Value::as_str) != Some(workspace)
    {
        return Err(REFUSED);
    }
    let query =
        query(args.get("symbol").ok_or(REFUSED)?, args.get("maxResults")).map_err(|_| REFUSED)?;
    let list = args
        .get("paths")
        .and_then(Value::as_array)
        .filter(|p| (1..=MAX_FILES).contains(&p.len()))
        .ok_or(REFUSED)?;
    let mut paths = BTreeSet::new();
    // Reject any ungranted, non-Rust, or malformed member before opening any
    // member. No path selection is derived from code or parser output.
    for item in list {
        let path = item
            .as_str()
            .filter(|p| granted.contains(*p) && rust_path(p))
            .ok_or(REFUSED)?;
        if !paths.insert(path) {
            return Err(REFUSED);
        }
    }
    let mut remaining = MAX_ALL_SOURCES;
    let mut bodies = Vec::with_capacity(paths.len());
    for path in paths {
        let bytes = read_granted(path).map_err(|_| REFUSED)?;
        if bytes.len() > MAX_SOURCE || bytes.len() > remaining || bytes.contains(&0) {
            return Err(REFUSED);
        }
        remaining -= bytes.len();
        bodies.push((path, String::from_utf8(bytes).map_err(|_| REFUSED)?));
    }
    let sources: Vec<_> = bodies
        .iter()
        .map(|(path, text)| Source {
            path,
            text,
            test: test_path(path),
        })
        .collect();
    let SymbolFacts {
        mut projection,
        file_evidence,
    } = lookup(query, &sources).map_err(|_| REFUSED)?;
    projection["workspace"] = json!(workspace);
    projection["scope"] = json!("explicitFileGrant");
    projection["sourceFiles"] = json!(file_evidence);
    projection["atomicMultiFileSnapshot"] = json!(false);
    let result = json!({
        "content":[{"type":"text","text":"Rust name lookup in the selected granted files. No semantic reference resolution or source text."}],
        "structuredContent":projection,"isError":false,
    });
    bounded(&result).map_err(|_| REFUSED)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn perform(
        req: Value,
        read: impl FnMut(&str) -> Result<Vec<u8>, &'static str>,
    ) -> Result<Value, &'static str> {
        let paths = BTreeSet::from([
            "engine/main.rs".into(),
            "test-cases/smoke_spec.rs".into(),
            "secret.txt".into(),
        ]);
        call(req.as_object().unwrap(), "repo", &paths, read)
    }

    #[test]
    fn refusals_preflight_the_whole_request_without_any_file_reads() {
        for req in [
            json!({"workspace":"repo","paths":["engine/main.rs","ungranted.rs"],"symbol":"scan"}),
            json!({"workspace":"repo","paths":["engine/main.rs","secret.txt"],"symbol":"scan"}),
            json!({"workspace":"repo","paths":["engine/main.rs","engine/main.rs"],"symbol":"scan"}),
            json!({"workspace":"wrong","paths":["engine/main.rs"],"symbol":"scan"}),
            json!({"workspace":"repo","paths":["engine/main.rs"],"symbol":"scan()"}),
            json!({"workspace":"repo","paths":["engine/main.rs"],"symbol":"scan","maxResults":0}),
            json!({"workspace":"repo","paths":["engine/main.rs"],"symbol":"scan","source":"fn scan(){}"}),
        ] {
            assert_eq!(
                perform(req, |_| panic!("invalid request must not open files")),
                Err(REFUSED)
            );
        }
    }

    #[test]
    fn lookup_binds_real_allowed_path_names_and_never_returns_partial_evidence() {
        let req = json!({"workspace":"repo","paths":["test-cases/smoke_spec.rs","engine/main.rs"],"symbol":"scan"});
        let mut opened = vec![];
        let result = perform(req.clone(), |path| {
            opened.push(path.to_owned());
            Ok(if path == "engine/main.rs" {
                b"fn scan() { let _ = \"SENSITIVE_BODY\"; }".to_vec()
            } else {
                b"fn test() { scan(); }".to_vec()
            })
        })
        .unwrap();
        let found = &result["structuredContent"];
        assert_eq!(opened, ["engine/main.rs", "test-cases/smoke_spec.rs"]);
        assert_eq!(found["definitions"][0]["path"], "engine/main.rs");
        assert_eq!(found["calls"][0]["path"], "test-cases/smoke_spec.rs");
        assert_eq!(found["calls"][0]["test"], true);
        assert_eq!(
            found["sourceFiles"][0]["sha256"],
            found["definitions"][0]["sourceSha256"]
        );
        assert!(!result.to_string().contains("SENSITIVE_BODY"));
        assert_eq!(
            perform(req, |path| Ok(if path == "engine/main.rs" {
                b"fn scan() {}".to_vec()
            } else {
                b"fn broken(".to_vec()
            })),
            Err(REFUSED)
        );
    }
}
