//! Positive named export/import navigation for two already-granted JS
//! siblings. This is first-line syntactic evidence, not graph or resolution.
use crate::released_import_impact as pair;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

pub(crate) const NAME: &str = "relai_inspect";
pub(crate) const ACTION: &str = "related";
const ASYNC_EXPORT_PREFIX: &str = "export async function ";
const REFUSED: &str = "Related export unavailable. One simple exact symbol and a matching explicit export/import in the two granted JavaScript files are required.";

pub(crate) fn tool(mut base: Value) -> Value {
    let old = base["inputSchema"].clone();
    let mut fields = old["properties"].clone();
    if let Some(actions) = fields["action"]["enum"].as_array_mut() {
        actions.push(json!(ACTION));
    }
    fields["symbol"] =
        json!({"type":"string","minLength":3,"maxLength":64,"pattern":"^[a-z][a-z0-9]*$"});
    let related_schema = json!({
        "type":"object","additionalProperties":false,"required":["workspace","action","symbol"],
        "properties":{"workspace":fields["workspace"],
            "action":{"type":"string","const":ACTION},"symbol":fields["symbol"],
            "maxResults":{"type":"number","minimum":2,"maximum":1000}}
    });
    let text = base["description"].as_str().unwrap_or_default();
    base["description"] = json!(format!(
        "{text} related: find an exact named export function header (synchronous or async) and its literal named import (including a single as alias) in the two pregranted sibling JS files. No repository ranking, graph, body excerpts, or binding resolution."
    ));
    base["inputSchema"] = json!({
        "type":"object","required":["workspace","action"],"properties":fields,"additionalProperties":false,
        "allOf":[{"if":{"required":["action"],"properties":{"action":{"const":ACTION}}},
                  "then":related_schema,"else":old}]
    });
    base
}

fn query(name: &str) -> bool {
    name.len() >= 3
        && pair::identifier(name)
        && name.as_bytes()[0].is_ascii_lowercase()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

fn trimmed(bytes: &[u8]) -> Option<&str> {
    if bytes.len() > pair::PREFIX_CAP {
        return None;
    }
    Some(std::str::from_utf8(bytes).ok()?.trim_matches([' ', '\t']))
}

pub(crate) fn export_header<'a>(bytes: &'a [u8], name: &str) -> Option<&'a str> {
    // Keep the original synchronous header contract for the grant review.
    named_function_header(bytes, name, "export function ")
}

fn related_export_header<'a>(bytes: &'a [u8], name: &str) -> Option<&'a str> {
    export_header(bytes, name).or_else(|| named_function_header(bytes, name, ASYNC_EXPORT_PREFIX))
}

fn named_function_header<'a>(bytes: &'a [u8], name: &str, prefix: &str) -> Option<&'a str> {
    let line = trimmed(bytes)?;
    let tail = line
        .strip_prefix(prefix)?
        .strip_prefix(name)?
        .strip_prefix('(')?;
    let (args, closing) = tail.split_once(')')?;
    if closing.trim_matches([' ', '\t']) != "{" {
        return None;
    }
    let mut params = BTreeSet::new();
    if !args.trim_matches([' ', '\t']).is_empty() {
        for arg in args.split(',') {
            let arg = arg.trim_matches([' ', '\t']);
            if params.len() == 4 || !pair::identifier(arg) || !params.insert(arg) {
                return None;
            }
        }
    }
    Some(line)
}

fn matches_named_import(line: &str, target_leaf: &str, symbol: &str) -> bool {
    if pair::named_literal(line.as_bytes(), target_leaf) == Some(symbol) {
        return true;
    }
    let Some(after_import) = line
        .strip_prefix("import")
        .filter(|rest| rest.starts_with([' ', '\t']))
    else {
        return false;
    };
    let Some((clause, tail)) = after_import
        .trim_start_matches([' ', '\t'])
        .strip_prefix('{')
        .and_then(|rest| rest.split_once('}'))
    else {
        return false;
    };
    let mut tokens = clause.split([' ', '\t']).filter(|token| !token.is_empty());
    let (Some(original), Some("as"), Some(local), None) =
        (tokens.next(), tokens.next(), tokens.next(), tokens.next())
    else {
        return false;
    };
    if original != symbol || !pair::identifier(local) {
        return false;
    }
    // Reuse the exact literal-sibling matcher with the original export name.
    // The unmodified first line is returned, and the alias is not resolved.
    let simple = format!("import {{ {original} }}{tail}");
    pair::named_literal(simple.as_bytes(), target_leaf) == Some(symbol)
}

pub(crate) fn call(
    args: &Map<String, Value>,
    workspace: &str,
    paths: &BTreeSet<String>,
    mut first_line: impl FnMut(&str) -> Option<Vec<u8>>,
) -> Result<Value, &'static str> {
    if args
        .keys()
        .any(|k| !matches!(k.as_str(), "workspace" | "action" | "symbol" | "maxResults"))
        || args.get("workspace").and_then(Value::as_str) != Some(workspace)
        || args.get("action").and_then(Value::as_str) != Some(ACTION)
        || args
            .get("maxResults")
            .is_some_and(|v| !v.as_f64().is_some_and(|n| (2.0..=1000.0).contains(&n)))
        || !pair::advertises(paths)
    {
        return Err(REFUSED);
    }
    let symbol = args
        .get("symbol")
        .and_then(Value::as_str)
        .filter(|s| query(s))
        .ok_or(REFUSED)?;
    let a = paths.first().ok_or(REFUSED)?;
    let b = paths.last().ok_or(REFUSED)?;
    let a_header = first_line(a).ok_or(REFUSED)?;
    let b_header = first_line(b).ok_or(REFUSED)?;
    // Both opens are from the immutable grant; neither request nor source
    // constructs an alternative filesystem path.
    let (exporter, imported_by, export, import_bytes) =
        if let Some(export) = related_export_header(&a_header, symbol) {
            (a, b, export, &b_header)
        } else if let Some(export) = related_export_header(&b_header, symbol) {
            (b, a, export, &a_header)
        } else {
            return Err(REFUSED);
        };
    let import = trimmed(import_bytes).ok_or(REFUSED)?;
    if !matches_named_import(import, pair::names(exporter).1, symbol) {
        return Err(REFUSED);
    }
    Ok(json!({
        "isError":false,
        "content":[{"type":"text","text":"Exact named export and importing file within the existing grant. Only the two verified first-line headers are returned."}],
        "structuredContent":{
            "ok":true,"workspace":workspace,"action":ACTION,"query":symbol,
            "strategy":"explicit-named-export-import-headers","coverage":"exactGrantedSiblingPair",
            "files":[
                {"path":exporter,"language":"javascript","test":pair::test_name(exporter),
                    "reasons":[format!("exact-symbol:{symbol}")],"snippets":[{"line":1,"text":export}]},
                {"path":imported_by,"language":"javascript","test":pair::test_name(imported_by),
                    "reasons":[format!("direct-named-import:{symbol}")],"snippets":[{"line":1,"text":import}]}
            ],
            "relation":{"symbol":symbol,"exportedFrom":exporter,"importedBy":imported_by,
                "exportLine":1,"importLine":1,"observation":"lexicalDeclarationHeaders"},
            "matchCount":2,"truncated":false,"rankingPerformed":false,
            "semanticResolution":false,"completeRepositoryEvidence":false,"sourceBodyReturned":false,
            "next":"Use the two line locations for direct review. Other files and module resolution were not inspected."
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn supports_only_plain_unambiguous_export_headers() {
        let row = b"export function calibrate(n, option) {";
        assert_eq!(
            export_header(row, "calibrate"),
            Some(std::str::from_utf8(row).unwrap())
        );
        for row in [
            b"// export function calibrate(n) {".as_slice(),
            b"export default function calibrate(n) {",
            b"export function calibrate(n=0) {",
            b"export function calibrate(n,n) {",
            b"export function calibrate(n) { return n; }",
            b"export function calibrateother(n) {",
            b"export function calibrate(n) { // private",
        ] {
            assert!(export_header(row, "calibrate").is_none());
        }
    }

    #[test]
    fn alias_only_matches_the_original_export_name_and_the_exact_sibling() {
        let line = "import { calibrate \tas\tlocal } from './base.js';";
        assert!(matches_named_import(line, "base.js", "calibrate"));
        assert!(!matches_named_import(line, "base.js", "local"));
        assert!(!matches_named_import(line, "other.js", "calibrate"));
        for invalid in [
            "import { calibrate as local, another } from './base.js';",
            "import { calibrate as local, } from './base.js';",
            "import { calibrate as return } from './base.js';",
            "import { calibrate as local as other } from './base.js';",
            "import { another as calibrate } from './base.js';",
            "import { calibrate as local } from './base';",
        ] {
            assert!(!matches_named_import(invalid, "base.js", "calibrate"));
        }
    }

    #[test]
    fn async_export_uses_the_same_exact_pair_and_original_imported_name() {
        let paths = BTreeSet::from(["src/base.js".into(), "src/peer.test.js".into()]);
        let args = json!({"workspace":"owned","action":ACTION,"symbol":"calibrate"});
        let export = b"export async function calibrate(amount, fee) {";
        assert!(export_header(export, "calibrate").is_none());
        assert_eq!(
            export_header(b"export function calibrate(amount, fee) {", "calibrate"),
            Some("export function calibrate(amount, fee) {")
        );
        let test = |import: &[u8]| {
            call(args.as_object().unwrap(), "owned", &paths, |path| {
                Some(if path == "src/base.js" {
                    export.to_vec()
                } else {
                    import.to_vec()
                })
            })
        };
        let reply = test(b"import { calibrate } from './base.js';").unwrap();
        let result = &reply["structuredContent"];
        assert_eq!(
            result["files"][0]["snippets"][0]["text"],
            str::from_utf8(export).unwrap()
        );
        assert_eq!(result["relation"]["importLine"], 1);
        assert_eq!(result["sourceBodyReturned"], false);
        let aliased = "import { calibrate as local } from './base.js';";
        let reply = test(aliased.as_bytes()).unwrap();
        let result = &reply["structuredContent"];
        assert_eq!(result["relation"]["symbol"], "calibrate");
        assert_eq!(result["files"][1]["snippets"][0]["text"], aliased);
        assert_eq!(
            test(b"import { other as calibrate } from './base.js';"),
            Err(REFUSED)
        );
        assert_eq!(
            test(b"import { calibrate } from './other.js';"),
            Err(REFUSED)
        );
        for invalid in [
            b"export default async function calibrate() {".as_slice(),
            b"export async function* calibrate() {",
            b"export async function calibrate(amount=1) {",
            b"export async function calibrate() { return 1; }",
        ] {
            assert!(related_export_header(invalid, "calibrate").is_none());
        }
    }

    #[test]
    fn named_relation_is_directional_and_requires_same_requested_binding() {
        let paths = BTreeSet::from(["src/base.js".into(), "src/peer.test.js".into()]);
        let args = json!({"workspace":"owned","action":ACTION,"symbol":"calibrate"});
        let test = |import: &[u8]| {
            call(args.as_object().unwrap(), "owned", &paths, |path| {
                Some(if path == "src/base.js" {
                    b"export function calibrate(n) {".to_vec()
                } else {
                    import.to_vec()
                })
            })
        };
        let positive = test(b"import { calibrate } from './base.js';").unwrap();
        assert_eq!(positive["structuredContent"]["files"][1]["test"], true);
        assert_eq!(
            positive["structuredContent"]["relation"]["exportedFrom"],
            "src/base.js"
        );
        assert_eq!(test(b"import { another } from './base.js';"), Err(REFUSED));
        assert_eq!(
            test(b"import { calibrate } from './something.js';"),
            Err(REFUSED)
        );
        let invalid = json!({"workspace":"owned","action":ACTION,"symbol":"calibrate","paths":["src/base.js"]});
        assert_eq!(
            call(invalid.as_object().unwrap(), "owned", &paths, |_| panic!(
                "fail before read"
            )),
            Err(REFUSED)
        );
    }
}
