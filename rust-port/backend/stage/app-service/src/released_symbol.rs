//! Canonical Rel.AI 1.3.0 symbol declaration subset for one immutable Rust grant.
//! No argument accepts a path, content, provider, index or additional scope.
use crate::inspect_syntax::granted_declarations;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, io};

#[path = "inspect_owned_parse.rs"]
pub(crate) mod inspect_owned_parse;

#[path = "released_scalar_alias.rs"]
mod released_scalar_alias;

pub(crate) const NAME: &str = "relai_inspect";
pub(crate) const MAX_FILE_BYTES: u64 = 8 * 1024;
const MAX_PATH_BYTES: usize = 240;
const MAX_SYMBOL_BYTES: usize = 128;
const REFUSED: &str = "Symbol unavailable. One ordinary Rust file grant and an unambiguous supported top-level declaration are required.";

pub(crate) fn tool() -> Value {
    let tool = json!({
        "name":NAME,"title":"Inspect Code Relationships",
        "description":"Locate one unambiguous top-level Rust function, struct, enum, or plain scalar type alias by simple name within the single explicitly granted Rust file. Returns only declaration facts and the current complete file hash. Alias lookup does not resolve types or imports. No repository-wide lookup, references, source text, language server, compiler, or command.",
        "inputSchema":{"type":"object","additionalProperties":false,
            "required":["workspace","action","symbol"],
            "properties":{
                "workspace":{"type":"string"},
                "action":{"type":"string","enum":["symbol"]},
                "symbol":{"type":"string","minLength":1,"maxLength":MAX_SYMBOL_BYTES,"pattern":"^[A-Za-z_][A-Za-z0-9_]*$"},
                "maxResults":{"type":"number","minimum":1,"maximum":1000}
            }},
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
    });
    #[cfg(feature = "released-rust-references")]
    return crate::released_references::augment_tool(tool);
    #[cfg(not(feature = "released-rust-references"))]
    tool
}

pub(crate) fn path_subject(
    paths: &BTreeSet<String>,
    eligible: impl Fn(&str) -> bool,
) -> Option<&str> {
    (paths.len() == 1)
        .then(|| paths.first().map(String::as_str))
        .flatten()
        .filter(|path| {
            path.len() <= MAX_PATH_BYTES
                && eligible(path)
                && path.rsplit('/').next().is_some_and(|leaf| {
                    leaf.rsplit_once('.').is_some_and(|(base, extension)| {
                        !base.is_empty() && extension.eq_ignore_ascii_case("rs")
                    })
                })
        })
}

pub(crate) fn advertises(paths: &BTreeSet<String>, eligible: impl Fn(&str) -> bool) -> bool {
    path_subject(paths, eligible).is_some()
}

fn ordinary_identifier(value: &str) -> bool {
    value.len() <= MAX_SYMBOL_BYTES
        && value
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn is_test_path(path: &str) -> bool {
    let folded = path.to_ascii_lowercase();
    let mut components = folded.rsplit('/');
    let leaf = components.next().unwrap_or_default();
    components.any(|dir| matches!(dir, "test" | "tests" | "__tests__"))
        || leaf
            .split(['.', '_', '-'])
            .any(|word| matches!(word, "test" | "spec"))
}

// This additional local navigation branch observes a declarative interface, not
// trait resolution. Only one top-level item, no attributes/macros, implementations,
// inherited/generic traits, or associated declarations other than simple methods.
fn local_plain_trait(file: &syn::File, item: &syn::ItemTrait, name: &str, source: &str) -> bool {
    use syn::{FnArg, ReceiverKind, ReturnType, Safety, TraitItem, Type, Visibility};
    let no_generics =
        |g: &syn::Generics| g.lt_token.is_none() && g.params.is_empty() && g.where_clause.is_none();
    if file.items.len() != 1
        || file.shebang.is_some()
        || !file.attrs.is_empty()
        || !item.attrs.is_empty()
        || !matches!(item.vis, Visibility::Inherited | Visibility::Public(_))
        || source.get(item.ident.span().byte_range()) != Some(name)
        || item.modifiers.require_empty().is_err()
        || item.unsafety.is_some()
        || !no_generics(&item.generics)
        || item.colon_token.is_some()
        || !item.supertraits.is_empty()
    {
        return false;
    }
    let mut seen = BTreeSet::new();
    item.items.iter().all(|member| {
        let TraitItem::Fn(method) = member else {
            return false;
        };
        let sig = &method.sig;
        let Some(label) = source.get(sig.ident.span().byte_range()) else {
            return false;
        };
        if !method.attrs.is_empty()
            || method.modifiers.require_empty().is_err()
            || method.default.is_some()
            || method.semi_token.is_none()
            || !ordinary_identifier(label)
            || label == name
            || !seen.insert(label)
            || sig.constness.is_some()
            || sig.asyncness.is_some()
            || !matches!(sig.safety, Safety::Default)
            || sig.abi.is_some()
            || !no_generics(&sig.generics)
            || sig.variadic.is_some()
            || sig.inputs.len() != 1
        {
            return false;
        }
        let Some(FnArg::Receiver(rx)) = sig.inputs.first() else {
            return false;
        };
        if !rx.attrs.is_empty()
            || rx.mutability.is_some()
            || !matches!(rx.kind, ReceiverKind::Reference(_, None, _))
        {
            return false;
        }
        match &sig.output {
            ReturnType::Default => true,
            ReturnType::Type(_, ty) => {
                let Type::Path(path) = ty.as_ref() else {
                    return false;
                };
                let Some(seg) = path.path.segments.first() else {
                    return false;
                };
                path.attrs.is_empty()
                    && path.qself.is_none()
                    && path.path.leading_colon.is_none()
                    && path.path.segments.len() == 1
                    && seg.arguments.is_empty()
                    && source
                        .get(seg.ident.span().byte_range())
                        .is_some_and(released_scalar_alias::scalar_spelling)
            }
        }
    })
}

pub(crate) fn local_trait_tool(mut tool: Value) -> Value {
    if let Some(description) = tool["description"].as_str() {
        tool["description"] = json!(format!(
            "{description} Local symbol lookup also locates a plain Rust trait declared alone in the granted file. It may have required &self or &mut self methods with scalar or implicit unit returns. No method bodies, type resolution, or implementation lookup."
        ));
    }
    tool
}

fn top_level_kind(source: &str, name: &str, allow_local_trait: bool) -> Option<&'static str> {
    // The existing outline has already checked complete syntax, file length,
    // token/group/delimiter budgets. Its preview visitor does not distinguish
    // module declarations or methods in every case, so require a direct file
    // item on the same exact bytes before claiming any top-level declaration.
    let file = syn::parse_file(source).ok()?;
    let mut found = file.items.iter().filter_map(|item| {
        let (name_token, kind) = match item {
            syn::Item::Fn(item) => (&item.sig.ident, "function"),
            syn::Item::Struct(item) => (&item.ident, "struct"),
            syn::Item::Enum(item) => (&item.ident, "enum"),
            syn::Item::Trait(item)
                if allow_local_trait && local_plain_trait(&file, item, name, source) =>
            {
                (&item.ident, "trait")
            }
            syn::Item::Type(item)
                if item.ident == name
                    && released_scalar_alias::admits(&file, item, name, source) =>
            {
                (&item.ident, "type")
            }
            _ => return None,
        };
        (name_token == name).then_some(kind)
    });
    let result = found.next()?;
    found.next().is_none().then_some(result)
}

pub(crate) fn dispatch(
    args: &Map<String, Value>,
    workspace: &str,
    paths: &BTreeSet<String>,
    eligible: impl Fn(&str) -> bool,
    read: impl FnOnce(&str) -> io::Result<Vec<u8>>,
) -> Result<Value, &'static str> {
    #[cfg(feature = "released-rust-references")]
    if args.get("action").and_then(Value::as_str) == Some(crate::released_references::ACTION) {
        return crate::released_references::call(args, workspace, paths, eligible, read);
    }
    call(args, workspace, paths, eligible, read)
}

pub(crate) fn call(
    args: &Map<String, Value>,
    workspace: &str,
    paths: &BTreeSet<String>,
    eligible: impl Fn(&str) -> bool,
    read: impl FnOnce(&str) -> io::Result<Vec<u8>>,
) -> Result<Value, &'static str> {
    call_scoped(args, workspace, paths, eligible, read, false)
}

pub(crate) fn call_scoped(
    args: &Map<String, Value>,
    workspace: &str,
    paths: &BTreeSet<String>,
    eligible: impl Fn(&str) -> bool,
    read: impl FnOnce(&str) -> io::Result<Vec<u8>>,
    allow_local_trait: bool,
) -> Result<Value, &'static str> {
    if args.keys().any(|key| {
        !matches!(
            key.as_str(),
            "workspace" | "action" | "symbol" | "maxResults"
        )
    }) || args.get("workspace").and_then(Value::as_str) != Some(workspace)
        || args.get("action").and_then(Value::as_str) != Some("symbol")
        || args
            .get("maxResults")
            .is_some_and(|v| v.as_f64().is_none_or(|n| !(1.0..=1_000.0).contains(&n)))
    {
        return Err(REFUSED);
    }
    let symbol = args
        .get("symbol")
        .and_then(Value::as_str)
        .filter(|value| ordinary_identifier(value))
        .ok_or(REFUSED)?;
    let path = path_subject(paths, eligible).ok_or(REFUSED)?;
    let bytes = read(path).map_err(|_| REFUSED)?;
    if bytes.len() as u64 > MAX_FILE_BYTES || bytes.contains(&0) {
        return Err(REFUSED);
    }
    let source = std::str::from_utf8(&bytes).map_err(|_| REFUSED)?;
    // The checked descriptor snapshot is the only read. Scope and join all
    // span-bearing work together; no parser state can stay on dispatch threads.
    inspect_owned_parse::once(REFUSED, || {
        project_symbol(
            workspace,
            path,
            symbol,
            source,
            allow_local_trait && crate::released_read::ordinary_navigation_label(path),
        )
    })
}

fn project_symbol(
    workspace: &str,
    path: &str,
    symbol: &str,
    source: &str,
    allow_local_trait: bool,
) -> Result<Value, &'static str> {
    let declarations = granted_declarations(source).map_err(|_| REFUSED)?;
    let kind = top_level_kind(source, symbol, allow_local_trait).ok_or(REFUSED)?;
    let mut candidates = declarations.iter().filter(|row| row["name"] == symbol);
    let hit = candidates.next().ok_or(REFUSED)?;
    if candidates.next().is_some() || hit["qualifiedName"] != symbol || hit["kind"] != kind {
        return Err(REFUSED);
    }
    let line = hit["startLine"]
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or(REFUSED)?;
    let column = hit["startColumn"]
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or(REFUSED)?;
    let end_line = hit["endLine"]
        .as_u64()
        .filter(|n| *n >= line)
        .ok_or(REFUSED)?;
    let end_column = hit["endColumn"]
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or(REFUSED)?;
    if end_line == line && end_column <= column {
        return Err(REFUSED);
    }
    Ok(json!({
        "isError":false,
        "content":[{"type":"text","text":"Located one matching Rust declaration in the explicitly granted file. This is not a repository-wide lookup."}],
        "structuredContent":{
            "ok":true,"workspace":workspace,"action":"symbol","symbol":symbol,"definitionCount":1,
            "definitions":[{"name":symbol,"qualifiedName":symbol,"kind":kind,"path":path,"language":"rust",
                "test":is_test_path(path),"line":line,"column":column,"endLine":end_line,"endColumn":end_column,
                "sourceSha256":format!("{:x}",Sha256::digest(source.as_bytes()))}],
            "coverage":"explicitSingleRustFileGrant","syntaxOnly":true,"completeRepositoryEvidence":false,
            "notInspected":["repositoryIndex","references","calls","languageServers","sourceExcerpts","otherFiles"]
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    fn symbol_grant(source: &[u8]) -> Result<Value, &'static str> {
        call(
            json!({"workspace":"here","action":"symbol","symbol":"need"})
                .as_object()
                .unwrap(),
            "here",
            &paths(&["tests/sample.rs"]),
            |_| true,
            |_| Ok(source.to_vec()),
        )
    }

    #[test]
    fn publishes_only_current_unique_selected_definition_facts() {
        let source = b"\r\n    pub fn need(){ let _=\"NO_SOURCE_EXCERPT\"; }\r\n";
        let wire = symbol_grant(source).unwrap();
        let facts = &wire["structuredContent"];
        assert_eq!(facts["definitionCount"], 1);
        assert_eq!(facts["definitions"][0]["line"], 2);
        assert_eq!(facts["definitions"][0]["column"], 5);
        assert_eq!(facts["definitions"][0]["test"], true);
        assert_eq!(
            facts["definitions"][0]["sourceSha256"],
            format!("{:x}", Sha256::digest(source))
        );
        for key in [
            "references",
            "referenceCount",
            "callCount",
            "index",
            "provider",
            "text",
        ] {
            assert!(facts.get(key).is_none());
            assert!(facts["definitions"][0].get(key).is_none());
        }
        assert!(!wire.to_string().contains("NO_SOURCE_EXCERPT"));
    }

    #[test]
    fn non_direct_ambiguous_or_unsupported_produces_no_partial_facts() {
        for original in [
            "mod outer { pub fn need(){} }",
            "struct T; impl T { fn need(){} }",
            "fn outer(){ fn need(){} } fn need() {}",
            "mod m { fn need() {} } fn need() {}",
            "fn need(){} fn need(){}",
            "pub const need: usize=1;",
            "fn need(){} fn unfinished(",
            "fn other(){}",
        ] {
            assert_eq!(
                symbol_grant(original.as_bytes()),
                Err(REFUSED),
                "{original}"
            );
        }
        assert!(symbol_grant(&vec![b' '; MAX_FILE_BYTES as usize + 1]).is_err());
        assert!(symbol_grant(b"fn need() {}\x00").is_err());
    }

    #[test]
    fn exact_read_once_and_ambient_span_survives_worker_success_and_refusal() {
        use std::cell::Cell;

        let ambient = "ambient_inert_witness"
            .parse::<proc_macro2::TokenStream>()
            .unwrap()
            .into_iter()
            .next()
            .unwrap()
            .span();
        let selected = "src/only.rs";
        let arguments = json!({"workspace":"here","action":"symbol","symbol":"need"});
        let allowed = paths(&[selected]);
        let count = Cell::new(0);
        for (case, text) in [
            (
                0,
                b"fn need() { let _ = \"no_returned_excerpt\"; }".as_slice(),
            ),
            (1, b"fn need() {} fn incomplete(".as_slice()),
        ] {
            let outcome = call(
                arguments.as_object().unwrap(),
                "here",
                &allowed,
                |path| path == selected,
                |path| {
                    assert_eq!(path, selected);
                    count.set(count.get() + 1);
                    Ok(text.to_vec())
                },
            );
            assert_eq!(count.get(), case + 1);
            if case == 0 {
                let wire = outcome.unwrap();
                assert_eq!(
                    wire["structuredContent"]["definitions"][0]["path"],
                    selected
                );
                assert!(!wire.to_string().contains("no_returned_excerpt"));
            } else {
                assert_eq!(outcome, Err(REFUSED));
            }
            assert_eq!(
                ambient.source_text().as_deref(),
                Some("ambient_inert_witness")
            );
        }
        #[cfg(not(feature = "released-rust-references"))]
        assert_eq!(
            tool()["inputSchema"]["properties"]["action"]["enum"],
            json!(["symbol"])
        );
    }

    #[test]
    fn scope_and_args_reject_before_descriptor_callback() {
        let file = paths(&["src/one.rs"]);
        let multi = paths(&["src/one.rs", "docs/readme.txt"]);
        assert!(advertises(&file, |_| true));
        assert!(!advertises(&multi, |_| true));
        assert!(!advertises(&paths(&["test.txt"]), |_| true));
        assert!(!advertises(&paths(&["secrets/key.rs"]), |_| false));
        for (descriptor, args) in [
            (
                &multi,
                json!({"workspace":"here","action":"symbol","symbol":"need"}),
            ),
            (
                &file,
                json!({"workspace":"else","action":"symbol","symbol":"need"}),
            ),
            (
                &file,
                json!({"workspace":"here","action":"definition","symbol":"need"}),
            ),
            (
                &file,
                json!({"workspace":"here","action":"references","symbol":"need"}),
            ),
            (
                &file,
                json!({"workspace":"here","action":"symbol","symbol":"m::need"}),
            ),
            (
                &file,
                json!({"workspace":"here","action":"symbol","symbol":"need","path":"src/one.rs"}),
            ),
        ] {
            assert!(
                call(
                    args.as_object().unwrap(),
                    "here",
                    descriptor,
                    |_| true,
                    |_| unreachable!()
                )
                .is_err()
            );
        }
    }
}
