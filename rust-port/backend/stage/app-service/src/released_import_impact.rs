//! A positive, direct, literal JavaScript import edge inside two already
//! granted sibling files. No caller path lookup, module resolver, or index.
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

pub(crate) const ACTION: &str = "impact";
pub(crate) const NAME: &str = "relai_inspect";
pub(crate) const FILE_CAP: u64 = 16 * 1024;
pub(crate) const PREFIX_CAP: usize = 512;
const REFUSED: &str = "Direct import impact unavailable. Select one seed from a pregranted sibling JavaScript pair with an evidenced first-line literal import.";

pub(crate) fn names(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

pub(crate) fn ordinary(path: &str) -> bool {
    path.len() <= 160
        && crate::released_read::ordinary(path)
        && names(path)
            .1
            .strip_suffix(".js")
            .is_some_and(|stem| !stem.is_empty())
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
}

pub(crate) fn advertises(paths: &BTreeSet<String>) -> bool {
    paths.len() == 2
        && paths.iter().all(|p| ordinary(p))
        && names(paths.first().expect("two paths")).0 == names(paths.last().expect("two paths")).0
}

pub(crate) fn tool(architecture: Option<Value>) -> Value {
    let impact_description = "impact: report one direct first-line named ESM import (one binding, optionally renamed with as) from the exact pregranted sibling JavaScript file. Supply one granted seed in paths and maxDepth:1. No transitive resolution, graph, execution, or source excerpts.";
    let base = architecture.is_some();
    let mut t = architecture.unwrap_or_else(|| json!({
        "name":NAME,"title":"Inspect Code Relationships","description":impact_description,
        "inputSchema":{"type":"object","required":["workspace","action"],"additionalProperties":false,
            "properties":{"workspace":{"type":"string"},"action":{"type":"string","enum":[ACTION]}}},
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
    }));
    if base {
        t["description"] = json!(format!(
            "{} {}",
            t["description"].as_str().unwrap_or_default(),
            impact_description
        ));
        t["inputSchema"]["properties"]["action"]["enum"] = json!(["architecture", ACTION]);
    }
    let s = &mut t["inputSchema"];
    s["properties"]["paths"] =
        json!({"type":"array","minItems":1,"maxItems":1,"items":{"type":"string","maxLength":160}});
    s["properties"]["maxDepth"] = json!({"type":"number","const":1});
    s["properties"]["maxResults"] =
        json!({"type":"number","minimum":if base {1} else {2},"maximum":1000});
    s["allOf"] = json!([{
        "if":{"properties":{"action":{"const":ACTION}}},
        "then":{"required":["paths","maxDepth"],"properties":{"maxResults":{"minimum":2}}},
        "else":{"not":{"anyOf":[{"required":["paths"]},{"required":["maxDepth"]}]},"properties":{"maxResults":{"maximum":200}}}
    }]);
    t
}

pub(crate) fn identifier(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !matches!(
            name,
            "as" | "await"
                | "break"
                | "case"
                | "catch"
                | "class"
                | "const"
                | "continue"
                | "debugger"
                | "default"
                | "delete"
                | "do"
                | "else"
                | "enum"
                | "export"
                | "extends"
                | "false"
                | "finally"
                | "for"
                | "function"
                | "if"
                | "implements"
                | "import"
                | "in"
                | "instanceof"
                | "interface"
                | "let"
                | "new"
                | "null"
                | "package"
                | "private"
                | "protected"
                | "public"
                | "return"
                | "static"
                | "super"
                | "switch"
                | "this"
                | "throw"
                | "true"
                | "try"
                | "typeof"
                | "var"
                | "void"
                | "while"
                | "with"
                | "yield"
                | "arguments"
                | "eval"
        )
}

fn trim(s: &str) -> &str {
    s.trim_matches([' ', '\t'])
}
fn keyword<'a>(input: &'a str, word: &str) -> Option<&'a str> {
    let rest = input.strip_prefix(word)?;
    rest.starts_with([' ', '\t']).then(|| trim(rest))
}

fn literal_clause<'a>(line: &'a [u8], target_leaf: &str) -> Option<&'a str> {
    let line = std::str::from_utf8(line).ok()?;
    // Keep the same first-line static import and exact literal sibling check.
    // The raw brace clause is not yet admitted as a binding.
    let open = keyword(trim(line), "import")?.strip_prefix('{')?;
    let (binding, after) = open.split_once('}')?;
    let binding = trim(binding);
    let rest = trim(keyword(trim(after), "from")?.strip_suffix(';')?);
    let quote = rest.chars().next().filter(|q| matches!(q, '\'' | '"'))?;
    let matched = rest
        .strip_prefix(quote)?
        .strip_suffix(quote)?
        .strip_prefix("./")?;
    (matched == target_leaf).then_some(binding)
}

pub(crate) fn named_literal<'a>(line: &'a [u8], target_leaf: &str) -> Option<&'a str> {
    // Related-export navigation requires a simple unchanged binding.
    literal_clause(line, target_leaf).filter(|binding| identifier(binding))
}

fn literal_match(line: &[u8], target_leaf: &str) -> bool {
    let Some(clause) = literal_clause(line, target_leaf) else {
        return false;
    };
    if identifier(clause) {
        return true;
    }
    // The impact result reports the existing file edge, never the alias or a
    // semantic binding claim. Admit exactly three horizontal-space tokens.
    let mut tokens = clause.split([' ', '\t']).filter(|token| !token.is_empty());
    matches!(
        (tokens.next(), tokens.next(), tokens.next(), tokens.next()),
        (Some(original), Some("as"), Some(local), None)
            if identifier(original) && identifier(local)
    )
}

pub(crate) fn test_name(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower
        .split('/')
        .any(|x| matches!(x, "test" | "tests" | "__tests__"))
        || names(&lower)
            .1
            .split(['.', '_', '-'])
            .any(|x| matches!(x, "test" | "spec"))
}

pub(crate) fn call(
    args: &Map<String, Value>,
    workspace: &str,
    paths: &BTreeSet<String>,
    mut stable_seed: impl FnMut(&str) -> bool,
    mut first_line: impl FnMut(&str) -> Option<Vec<u8>>,
) -> Result<Value, &'static str> {
    if args.keys().any(|k| {
        !matches!(
            k.as_str(),
            "workspace" | "action" | "paths" | "maxDepth" | "maxResults"
        )
    }) || args.get("workspace").and_then(Value::as_str) != Some(workspace)
        || args.get("action").and_then(Value::as_str) != Some(ACTION)
        || args.get("maxDepth").and_then(Value::as_f64) != Some(1.0)
        || args
            .get("maxResults")
            .is_some_and(|v| !v.as_f64().is_some_and(|n| (2.0..=1000.0).contains(&n)))
        || !advertises(paths)
    {
        return Err(REFUSED);
    }
    let seed = args
        .get("paths")
        .and_then(Value::as_array)
        .and_then(|p| match p.as_slice() {
            [value] => value.as_str().filter(|path| paths.contains(*path)),
            _ => None,
        })
        .ok_or(REFUSED)?;
    // The request and import do not resolve or open a derived path: both
    // callbacks only receive existing immutable exact grant members.
    let importer = paths.iter().find(|p| *p != seed).ok_or(REFUSED)?;
    if !stable_seed(seed)
        || !first_line(importer).is_some_and(|line| literal_match(&line, names(seed).1))
    {
        return Err(REFUSED);
    }
    Ok(json!({"isError":false,
      "content":[{"type":"text","text":"One direct literal import in the exact granted file pair. Use this as a review hint, not full project impact."}],
      "structuredContent":{
        "ok":true,"workspace":workspace,"action":ACTION,
        "seeds":[seed],"maxDepth":1,"impactedPaths":[
          {"path":seed,"depth":0,"reason":"seed"},
          {"path":importer,"depth":1,"reason":format!("imports:{seed}")}],
        "impactedPathCount":2,"importEdges":[{"from":importer,"to":seed}],
        "affectedTests":if test_name(importer) {vec![importer]} else {Vec::new()},"truncated":false,
        "coverage":"exactGrantedSiblingPair","observation":"firstLineLiteralNamedImport",
        "completeRepositoryEvidence":false,"semanticResolution":false,"transitiveTraversal":false,
        "affectedTestsBasis":"importerFilenameOnly","sourceReturned":false,
        "next":"Review the shown direct import. No other files or runtime relationships were inspected."
      }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuses_false_imports_and_literal_widening() {
        for bytes in [
            b"// import { item } from './lib.js';".as_slice(),
            b"import{ item } from './lib.js';",
            b"import { item } from '../lib.js';",
            b"import { item } from './lib';",
            b"import { item } from './lib.js'; rogue",
            b"import { item as local, another } from './lib.js';",
            b"import { item as local, } from './lib.js';",
            b"import { item as local as second } from './lib.js';",
            b"import { item as return } from './lib.js';",
            b"import { item as local } from './lib';",
            b"import * as local from './lib.js';",
            b"import { default } from './lib.js';",
            b"import { item } from './lib.js' with {};",
        ] {
            assert!(!literal_match(bytes, "lib.js"), "{bytes:?}");
        }
        assert!(literal_match(
            b"  import { item } from '\x2e/lib.js' ;",
            "lib.js"
        ));
    }
    #[test]
    fn aliased_named_binding_evidences_only_the_exact_path_edge() {
        let alias = b"import { item  as\tlocal } from './lib.js';";
        assert!(literal_match(alias, "lib.js"));
        assert!(!literal_match(alias, "different.js"));
        assert!(named_literal(alias, "lib.js").is_none());
        assert!(named_literal(b"import { item } from './lib.js';", "lib.js").is_some());
    }

    #[test]
    fn does_not_touch_out_of_grant_or_transitive_requests() {
        let paths = BTreeSet::from(["src/lib.js".into(), "src/view.test.js".into()]);
        for req in [
            json!({"workspace":"other","action":ACTION,"paths":["src/lib.js"],"maxDepth":1}),
            json!({"workspace":"w","action":ACTION,"paths":["./src/lib.js"],"maxDepth":1}),
            json!({"workspace":"w","action":ACTION,"paths":["src/lib.js"],"maxDepth":2}),
        ] {
            assert_eq!(
                call(
                    req.as_object().unwrap(),
                    "w",
                    &paths,
                    |_| panic!("no module opener"),
                    |_| panic!("no importer reader")
                ),
                Err(REFUSED)
            );
        }
        let good = json!({"workspace":"w","action":ACTION,"paths":["src/lib.js"],"maxDepth":1});
        let reply = call(
            good.as_object().unwrap(),
            "w",
            &paths,
            |p| p == "src/lib.js",
            |p| (p == "src/view.test.js").then(|| b"import { item } from './lib.js';".to_vec()),
        )
        .unwrap();
        assert_eq!(
            reply["structuredContent"]["affectedTests"],
            json!(["src/view.test.js"])
        );
    }
}
