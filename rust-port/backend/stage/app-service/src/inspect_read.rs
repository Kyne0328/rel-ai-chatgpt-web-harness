//! Explicit-grant entry to a one-file Rust syntax outline. No user-supplied
//! source text, file discovery, language server, compiler, or command runner.
use crate::inspect_preview::granted_outline;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub(crate) const NAME: &str = "relai_preview_rust_outline";
const REFUSED: &str = "Rust outline denied or complete syntax evidence unavailable.";
const MAX_PATH_BYTES: usize = 240;
const MAX_RESPONSE_BYTES: usize = 48 * 1024;

pub(crate) fn rust_path(path: &str) -> bool {
    path.len() <= MAX_PATH_BYTES
        && !path.contains(['\\', ':'])
        && !path.chars().any(char::is_control)
        && !path
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == ".." || p.eq_ignore_ascii_case(".git"))
        && path
            .rsplit('/')
            .next()
            .and_then(|leaf| leaf.rsplit_once('.'))
            .is_some_and(|(base, extension)| {
                !base.is_empty() && extension.eq_ignore_ascii_case("rs")
            })
}

pub(crate) fn tool() -> Value {
    json!({
        "name":NAME,
        "description":"Outline one explicitly granted Rust source file. Returns declared names, source locations, simple imports and syntax relationships without source text, comments, literals, semantic or cross-file analysis, or execution.",
        "inputSchema":{
            "type":"object","required":["workspace","path"],"additionalProperties":false,
            "properties":{"workspace":{"type":"string"},"path":{"type":"string","maxLength":MAX_PATH_BYTES}}
        },
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
    })
}

pub(crate) fn call(
    args: &Map<String, Value>,
    workspace: &str,
    granted: &BTreeSet<String>,
    read_granted: impl FnOnce(&str) -> Result<Vec<u8>, &'static str>,
) -> Result<Value, &'static str> {
    if args
        .keys()
        .any(|k| !matches!(k.as_str(), "workspace" | "path"))
        || args.get("workspace").and_then(Value::as_str) != Some(workspace)
    {
        return Err(REFUSED);
    }
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .filter(|p| granted.contains(*p) && rust_path(p))
        .ok_or(REFUSED)?;
    // The caller owns immutable allowlist admission and the stable Linux file
    // descriptor. Never reopen a path or read anything the file refers to.
    let bytes = read_granted(path).map_err(|_| REFUSED)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| REFUSED)?;
    let mut outline = granted_outline(text).map_err(|_| REFUSED)?;
    outline["path"] = json!(path);
    outline["scope"] = json!("explicitFileGrant");
    outline["workspace"] = json!(workspace);
    outline["bytes"] = json!(bytes.len());
    outline["sha256"] = json!(format!("{:x}", Sha256::digest(&bytes)));
    outline["syntaxOnly"] = json!(true);
    outline["literalTextReturned"] = json!(false);
    let reply = json!({"content":[{"type":"text","text":"Rust syntax outline of one granted file. No contents, comments, or literals returned."}],
        "structuredContent":outline,"isError":false});
    if serde_json::to_vec(&reply).map_err(|_| REFUSED)?.len() > MAX_RESPONSE_BYTES {
        return Err(REFUSED);
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run(
        path: &str,
        read: impl FnOnce(&str) -> Result<Vec<u8>, &'static str>,
    ) -> Result<Value, &'static str> {
        let args = json!({"workspace":"repo","path":path});
        let allowed = BTreeSet::from([
            "src/lib.rs".into(),
            "note.txt".into(),
            "../outside.rs".into(),
        ]);
        call(args.as_object().unwrap(), "repo", &allowed, read)
    }

    #[test]
    fn grant_and_extension_are_checked_before_reading() {
        for path in [
            "note.txt",
            "../outside.rs",
            "not-granted.rs",
            "src/lib.rs/../lib.rs",
            "src\\lib.rs",
        ] {
            assert_eq!(run(path, |_| panic!("unauthorized read")), Err(REFUSED));
        }
    }

    #[test]
    fn comments_literals_and_opaque_expression_names_never_escape() {
        let source = r#"
use crate:: /* HIDDEN_IMPORT_COMMENT */ module::Record;
struct Row;
impl Named for opaque_type_macro!(HIDDEN_TYPE_TOKENS) {}
fn outline() {
    let _ = "HIDDEN_METHOD_RECEIVER".trim();
    ("HIDDEN_CALLEE_LITERAL")();
    table["HIDDEN_LOOKUP_KEY"]();
    Record::new();
}
"#;
        let output = run("src/lib.rs", |_| Ok(source.as_bytes().to_vec())).unwrap();
        let row = &output["structuredContent"];
        assert_eq!(row["path"], "src/lib.rs");
        assert_eq!(
            row["sha256"],
            format!("{:x}", Sha256::digest(source.as_bytes()))
        );
        assert_eq!(row["imports"], json!([{"kind":"use","specifier":"module"}]));
        assert_eq!(
            row["calls"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x["name"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["trim", "new"]
        );
        assert!(!output.to_string().contains("HIDDEN"));
    }
}
