//! Classify explicitly selected immutable-grant names. This module receives
//! no root handle, read callback, or source contents. Import hints can name
//! only a selected source and never see paths outside the selected set.
use crate::source_metadata_preview;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

pub(crate) const NAME: &str = "relai_preview_source_metadata";
const REFUSED: &str = "Source metadata denied or invalid for the selected granted names.";
const MAX_PATHS: usize = 16;
const MAX_IMPORTS: usize = 16;
const MAX_ENTRY_BYTES: usize = 240;
const MAX_INPUT_BYTES: usize = 8 * 1024;
const MAX_OUTPUT_BYTES: usize = 24 * 1024;

pub(crate) fn tool() -> Value {
    json!({
        "name":NAME,
        "description":"Classify selected exact granted filenames using Rel.AI 1.3.0 metadata, with optional JS/TS relative import hints limited to those names. Opens no files and does not verify existence or parse source.",
        "inputSchema":{
            "type":"object","required":["workspace","paths"],"additionalProperties":false,
            "properties":{
                "workspace":{"type":"string"},
                "paths":{"type":"array","minItems":1,"maxItems":MAX_PATHS,"uniqueItems":true,
                    "items":{"type":"string","minLength":1,"maxLength":MAX_ENTRY_BYTES}},
                "imports":{"type":"array","maxItems":MAX_IMPORTS,
                    "items":{"type":"object","required":["source","specifier"],"additionalProperties":false,
                        "properties":{
                            "source":{"type":"string","minLength":1,"maxLength":MAX_ENTRY_BYTES},
                            "specifier":{"type":"string","minLength":1,"maxLength":MAX_ENTRY_BYTES}
                        }
                    }
                }
            }
        },
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
    })
}

fn bounded_text(value: &Value, remaining: &mut usize) -> Result<(), &'static str> {
    let text = value
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= MAX_ENTRY_BYTES && s.len() <= *remaining)
        .ok_or(REFUSED)?;
    *remaining -= text.len();
    Ok(())
}

pub(crate) fn call(
    args: &Map<String, Value>,
    workspace: &str,
    granted: &BTreeSet<String>,
) -> Result<Value, &'static str> {
    if args
        .keys()
        .any(|key| !matches!(key.as_str(), "workspace" | "paths" | "imports"))
        || args.get("workspace").and_then(Value::as_str) != Some(workspace)
    {
        return Err(REFUSED);
    }
    let paths = args
        .get("paths")
        .and_then(Value::as_array)
        .filter(|p| (1..=MAX_PATHS).contains(&p.len()))
        .ok_or(REFUSED)?;
    let imports = args
        .get("imports")
        .map(|value| {
            value
                .as_array()
                .filter(|v| v.len() <= MAX_IMPORTS)
                .ok_or(REFUSED)
        })
        .transpose()?;
    let mut examined = BTreeSet::new();
    let mut remaining = MAX_INPUT_BYTES;
    for path in paths {
        bounded_text(path, &mut remaining)?;
        let exact = path
            .as_str()
            .filter(|p| granted.contains(*p))
            .ok_or(REFUSED)?;
        if !examined.insert(exact) {
            return Err(REFUSED);
        }
    }
    if let Some(imports) = imports {
        for record in imports {
            let record = record
                .as_object()
                .filter(|row| row.len() == 2)
                .ok_or(REFUSED)?;
            let source = record.get("source").ok_or(REFUSED)?;
            let specifier = record.get("specifier").ok_or(REFUSED)?;
            bounded_text(source, &mut remaining)?;
            bounded_text(specifier, &mut remaining)?;
            if !source.as_str().is_some_and(|src| examined.contains(src)) {
                return Err(REFUSED);
            }
        }
    }
    // Only already-admitted exact selected names reach the pure classifier.
    // Unselected grant members are deliberately not passed to its inventory.
    let mut fields = Map::new();
    fields.insert("paths".into(), json!(paths));
    if let Some(imports) = imports {
        fields.insert("imports".into(), json!(imports));
    }
    let mut projection =
        source_metadata_preview::preview(&Value::Object(fields)).map_err(|_| REFUSED)?;
    projection["workspace"] = json!(workspace);
    projection["scope"] = json!("explicitGrantNames");
    projection["fileContentsRead"] = json!(false);
    projection["existenceVerified"] = json!(false);
    projection["enumeratedFilesystem"] = json!(false);
    let reply = json!({
        "content":[{"type":"text","text":"Metadata for the selected granted filenames only. No files or directories were opened."}],
        "structuredContent":projection,"isError":false,
    });
    if serde_json::to_vec(&reply).map_err(|_| REFUSED)?.len() > MAX_OUTPUT_BYTES {
        return Err(REFUSED);
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn perform(input: Value, paths: &[&str]) -> Result<Value, &'static str> {
        let grant = BTreeSet::from_iter(paths.iter().map(|path| path.to_string()));
        call(input.as_object().unwrap(), "repo", &grant)
    }

    #[test]
    fn refuses_lexical_aliases_unselected_import_sources_and_non_metadata_fields() {
        let allowed = &["src/view.ts", "src/widget.js", "src/extra.ts"];
        for invalid in [
            json!({"workspace":"repo","paths":["./src/view.ts"]}),
            json!({"workspace":"repo","paths":["src/view.ts","src\\widget.js"]}),
            json!({"workspace":"repo","paths":["src/view.ts","src/view.ts"]}),
            json!({"workspace":"other","paths":["src/view.ts"]}),
            json!({"workspace":"repo","paths":["src/view.ts"],"imports":[{"source":"src/extra.ts","specifier":"./view"}]}),
            json!({"workspace":"repo","paths":["src/view.ts"],"imports":[{"source":"src\\view.ts","specifier":"./view"}]}),
            json!({"workspace":"repo","paths":["src/view.ts"],"contents":"not authorized"}),
        ] {
            assert_eq!(perform(invalid, allowed), Err(REFUSED));
        }
    }

    #[test]
    fn unselected_even_granted_names_never_populate_import_candidates() {
        let allowed = &[
            "src/view.ts",
            "src/widget.js",
            "src/widget.ts",
            "tests/example.PY",
        ];
        let projection = perform(
            json!({"workspace":"repo","paths":["src/view.ts","src/widget.ts","tests/example.PY"],
            "imports":[{"source":"src/view.ts","specifier":"./widget"}]}),
            allowed,
        )
        .unwrap();
        let facts = &projection["structuredContent"];
        assert_eq!(facts["importTargets"][0]["targetPath"], "src/widget.ts");
        assert_eq!(facts["classifications"][2]["language"], "python");
        assert_eq!(facts["classifications"][2]["test"], true);
        assert_eq!(facts["fileContentsRead"], false);
        assert_eq!(facts["existenceVerified"], false);
        assert!(!projection.to_string().contains("src/widget.js"));
    }
}
