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
const MAX_SCALAR_DECLARATIONS: usize = 8;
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

// Separate ordinary local route; never used by the Rust grant, connector,
// Dashboard inventory, or preview capability checks.
pub(crate) fn local_typescript_path(paths: &BTreeSet<String>) -> Option<&str> {
    (paths.len() == 1)
        .then(|| paths.first().map(String::as_str))
        .flatten()
        .filter(|path| {
            path.len() <= MAX_PATH_BYTES
                && path.is_ascii()
                && crate::released_read::ordinary_navigation_label(path)
                && !path.split('/').any(|part| part.starts_with('.'))
                && path.rsplit('/').next().is_some_and(|leaf| {
                    leaf.strip_suffix(".ts")
                        .is_some_and(|stem| !stem.is_empty())
                })
        })
}

pub(crate) fn local_typescript_tool(path: &str) -> Value {
    let description = if path.ends_with(".d.ts") {
        "Locate one exact top-level interface or type alias in the sole explicitly granted visible TypeScript declaration file (.d.ts). A supported declaration-only file is required. Returns only declaration positions and file identity; no source, member or type data, language server, or other files."
    } else {
        "Locate one exact top-level interface or type alias in the sole explicitly granted visible TypeScript .ts file. The entire file must use the supported interface and type alias syntax only; no imports or value declarations. Returns only declaration positions and file identity; no source, member or type data, language server, or other files."
    };
    json!({
        "name":NAME,"title":"Inspect Code Relationships",
        "description":description,
        "inputSchema":{"type":"object","additionalProperties":false,
            "required":["workspace","action","symbol"],
            "properties":{"workspace":{"type":"string"},"action":{"type":"string","const":"symbol"},
                "symbol":{"type":"string","minLength":1,"maxLength":64,"pattern":"^[A-Za-z_][A-Za-z0-9_]*$"},
                "maxResults":{"type":"number","minimum":1,"maximum":1000}}},
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
    })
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
fn local_plain_trait(
    file: &syn::File,
    item: &syn::ItemTrait,
    name: &str,
    source: &str,
    visible_label: bool,
) -> bool {
    use syn::{
        FnArg, ReceiverKind, ReturnType, Safety, TraitItem, Type, Visibility, spanned::Spanned,
    };
    // Keep the lexical spelling check separate from any meaning of visibility.
    // The existing declaration visitor supplies its full original span.
    let ordinary_visibility = match &item.vis {
        Visibility::Inherited | Visibility::Public(_) => true,
        Visibility::Restricted(visibility) if visible_label => {
            visibility.in_token.is_none()
                && visibility.path.is_ident("crate")
                && source.get(visibility.span().byte_range()) == Some("pub(crate)")
        }
        _ => false,
    };
    let no_generics =
        |g: &syn::Generics| g.lt_token.is_none() && g.params.is_empty() && g.where_clause.is_none();
    if file.items.len() != 1
        || file.shebang.is_some()
        || !file.attrs.is_empty()
        || !item.attrs.is_empty()
        || !ordinary_visibility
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
            "{description} Local symbol lookup also locates a plain Rust trait declared alone in the granted file. In a visible file the precise pub(crate) spelling is also recognized. It may have required &self or &mut self methods with scalar or implicit unit returns. In a visible Rust file containing only one to eight distinct plain const or immutable static declarations, each with an explicit scalar type and simple literal initializer, lookup returns only the matching declaration location. No method bodies, initializer text or values, type resolution, or implementation lookup. A sole otherwise-supported plain scalar const or immutable static in a visible file may also use the precise pub(crate) spelling. A sole plain scalar type alias in a visible file may also use the precise pub(crate) spelling."
        ));
    }
    tool
}

// Test only lexical spelling in the already parsed declaration. This does
// not evaluate values, check overflow, resolve names, or invoke a compiler.
fn simple_scalar_literal(
    name: &syn::Ident,
    ty: &syn::Type,
    expr: &syn::Expr,
    source: &str,
    query: &str,
) -> bool {
    use syn::{Expr, Lit, Type};
    let (Type::Path(ty), Expr::Lit(expr)) = (ty, expr) else {
        return false;
    };
    if source.get(name.span().byte_range()) != Some(query)
        || released_scalar_alias::scalar_spelling(query)
        || ty.qself.is_some()
        || ty.path.leading_colon.is_some()
        || ty.path.segments.len() != 1
        || !ty.attrs.is_empty()
        || !expr.attrs.is_empty()
    {
        return false;
    }
    let Some(segment) = ty.path.segments.first() else {
        return false;
    };
    if !segment.arguments.is_empty() {
        return false;
    }
    let Some(scalar) = source
        .get(segment.ident.span().byte_range())
        .filter(|name| released_scalar_alias::scalar_spelling(name))
    else {
        return false;
    };
    match (scalar, &expr.lit) {
        ("bool", Lit::Bool(_)) | ("char", Lit::Char(_)) => true,
        ("f32" | "f64", Lit::Float(value)) => value.suffix().is_empty() || value.suffix() == scalar,
        (
            "u8" | "u16" | "u32" | "u64" | "u128" | "usize" | "i8" | "i16" | "i32" | "i64" | "i128"
            | "isize",
            Lit::Int(value),
        ) => value.suffix().is_empty() || value.suffix() == scalar,
        _ => false,
    }
}

fn simple_scalar_item_kind(
    item: &syn::Item,
    source: &str,
    name: &str,
    allow_exact_crate_visibility: bool,
) -> Option<&'static str> {
    use syn::{Visibility, spanned::Spanned};

    let ordinary_visibility = |visibility: &Visibility| match visibility {
        Visibility::Inherited | Visibility::Public(_) => true,
        Visibility::Restricted(restricted) if allow_exact_crate_visibility => {
            restricted.in_token.is_none()
                && restricted.path.is_ident("crate")
                && source.get(restricted.span().byte_range()) == Some("pub(crate)")
        }
        _ => false,
    };
    match item {
        syn::Item::Const(item)
            if item.attrs.is_empty()
                && ordinary_visibility(&item.vis)
                && item.generics.lt_token.is_none()
                && item.generics.params.is_empty()
                && item.generics.where_clause.is_none()
                && simple_scalar_literal(&item.ident, &item.ty, &item.expr, source, name) =>
        {
            Some("constant")
        }
        syn::Item::Static(item)
            if item.attrs.is_empty()
                && ordinary_visibility(&item.vis)
                && matches!(item.mutability, syn::StaticMutability::None)
                && simple_scalar_literal(&item.ident, &item.ty, &item.expr, source, name) =>
        {
            Some("variable")
        }
        _ => None,
    }
}

fn scalar_only_group(file: &syn::File, source: &str, query: &str) -> Option<&'static str> {
    if !(1..=MAX_SCALAR_DECLARATIONS).contains(&file.items.len())
        || !file.attrs.is_empty()
        || file.shebang.is_some()
    {
        return None;
    }
    if let [item] = file.items.as_slice() {
        // This function is called only for a visible file on the ordinary
        // local route. Restricted spelling still does not qualify in groups.
        return simple_scalar_item_kind(item, source, query, true);
    }
    // Validate the entire small syntax group before returning even a positive
    // prefix. Do not infer unambiguous identity when an unsupported or repeated
    // sibling is present. No sibling names or values leave the reply.
    let mut labels = BTreeSet::new();
    let mut found = None;
    for item in &file.items {
        let ident = match item {
            syn::Item::Const(item) => &item.ident,
            syn::Item::Static(item) => &item.ident,
            _ => return None,
        };
        let label = source
            .get(ident.span().byte_range())
            .filter(|label| *label != "_" && ordinary_identifier(label))?;
        if !labels.insert(label) {
            return None;
        }
        let kind = simple_scalar_item_kind(item, source, label, false)?;
        if label == query {
            found = Some(kind);
        }
    }
    found
}

fn top_level_kind(
    source: &str,
    name: &str,
    allow_local_declarations: bool,
    visible_label: bool,
) -> Option<&'static str> {
    // The existing outline has already checked complete syntax, file length,
    // token/group/delimiter budgets. Its preview visitor does not distinguish
    // module declarations or methods in every case, so require a direct file
    // item on the same exact bytes before claiming any top-level declaration.
    let file = syn::parse_file(source).ok()?;
    if allow_local_declarations
        && visible_label
        && let Some(kind) = scalar_only_group(&file, source, name)
    {
        return Some(kind);
    }
    let mut found = file.items.iter().filter_map(|item| {
        let (name_token, kind) = match item {
            syn::Item::Fn(item) => (&item.sig.ident, "function"),
            syn::Item::Struct(item) => (&item.ident, "struct"),
            syn::Item::Enum(item) => (&item.ident, "enum"),
            syn::Item::Trait(item)
                if allow_local_declarations
                    && local_plain_trait(&file, item, name, source, visible_label) =>
            {
                (&item.ident, "trait")
            }
            syn::Item::Type(item)
                if item.ident == name
                    && (released_scalar_alias::admits(&file, item, name, source)
                        || (allow_local_declarations
                            && visible_label
                            && released_scalar_alias::admits_local_crate(
                                &file, item, name, source,
                            ))) =>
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

fn symbol_request<'a>(
    args: &'a Map<String, Value>,
    workspace: &str,
) -> Result<&'a str, &'static str> {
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
    args.get("symbol")
        .and_then(Value::as_str)
        .filter(|value| ordinary_identifier(value))
        .ok_or(REFUSED)
}

pub(crate) fn call_local_typescript(
    args: &Map<String, Value>,
    workspace: &str,
    paths: &BTreeSet<String>,
    read: impl FnOnce(&str) -> io::Result<Vec<u8>>,
) -> Result<Value, &'static str> {
    const DTS_REFUSED: &str = "Symbol unavailable in the sole granted TypeScript declaration file.";
    let symbol = symbol_request(args, workspace).map_err(|_| DTS_REFUSED)?;
    if symbol.len() > 64 {
        return Err(DTS_REFUSED);
    }
    let path = local_typescript_path(paths).ok_or(DTS_REFUSED)?;
    let bytes = read(path).map_err(|_| DTS_REFUSED)?;
    if bytes.len() as u64 > MAX_FILE_BYTES || bytes.contains(&0) {
        return Err(DTS_REFUSED);
    }
    let source = std::str::from_utf8(&bytes).map_err(|_| DTS_REFUSED)?;
    // Plain .ts does not admit even inert value declarations as siblings.
    // The established .d.ts route keeps its original declaration dialect.
    let types_only = !path.ends_with(".d.ts");
    let declaration =
        crate::typescript_declaration_preview::local_symbol_row(source, symbol, types_only)
            .ok_or(DTS_REFUSED)?;
    Ok(json!({
        "isError":false,
        "content":[{"type":"text","text":"Located one matching TypeScript declaration in the explicitly granted file. No source or type data is returned."}],
        "structuredContent":{
            "ok":true,"workspace":workspace,"action":"symbol","symbol":symbol,"definitionCount":1,
            "definitions":[{"name":symbol,"qualifiedName":symbol,"kind":declaration["kind"],"path":path,
                "language":"typescript","test":is_test_path(path),"line":declaration["startLine"],
                "column":declaration["startColumn"],"endLine":declaration["endLine"],"endColumn":declaration["endColumn"],
                "sourceSha256":format!("{:x}",Sha256::digest(&bytes))}],
            "coverage":"explicitSingleTypeScriptDeclarationFileGrant","syntaxOnly":true,"completeRepositoryEvidence":false,
            "notInspected":["repositoryIndex","references","calls","languageServers","sourceExcerpts","typeResolution","otherFiles"]
        }
    }))
}

pub(crate) fn call_scoped(
    args: &Map<String, Value>,
    workspace: &str,
    paths: &BTreeSet<String>,
    eligible: impl Fn(&str) -> bool,
    read: impl FnOnce(&str) -> io::Result<Vec<u8>>,
    allow_local_declarations: bool,
) -> Result<Value, &'static str> {
    let symbol = symbol_request(args, workspace)?;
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
            allow_local_declarations && crate::released_read::ordinary_navigation_label(path),
        )
    })
}

fn project_symbol(
    workspace: &str,
    path: &str,
    symbol: &str,
    source: &str,
    allow_local_declarations: bool,
) -> Result<Value, &'static str> {
    let declarations = granted_declarations(source).map_err(|_| REFUSED)?;
    let visible_label = !path.split('/').any(|part| part.starts_with('.'));
    let kind =
        top_level_kind(source, symbol, allow_local_declarations, visible_label).ok_or(REFUSED)?;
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

    #[test]
    fn crate_visible_plain_trait_keeps_the_exact_span_and_no_member_facts() {
        let path = "tests/fixture.rs";
        let source = "/* 🐝 */ pub(crate) trait Shown {\r\n    fn Hidden(&self) -> u64;\r\n}\r\n";
        let granted = paths(&[path]);
        let req = json!({"workspace":"fixture","action":"symbol","symbol":"Shown","maxResults":1});
        let mut reads = 0;
        let response = call_scoped(
            req.as_object().unwrap(),
            "fixture",
            &granted,
            |_| true,
            |read| {
                assert_eq!(read, path);
                reads += 1;
                Ok(source.as_bytes().to_vec())
            },
            true,
        )
        .unwrap();
        assert_eq!(reads, 1);
        let definitions = &response["structuredContent"]["definitions"];
        assert_eq!(
            definitions,
            &json!([{
                "name":"Shown","qualifiedName":"Shown","kind":"trait","path":path,"language":"rust","test":true,
                "line":1,"column":10,"endLine":3,"endColumn":2,
                "sourceSha256":format!("{:x}", Sha256::digest(source.as_bytes()))
            }])
        );
        assert!(!response.to_string().contains("Hidden"));
        assert!(!response.to_string().contains("🐝"));
        for (paths, local) in [(granted, false), (paths(&["tests/.fixture.rs"]), true)] {
            assert_eq!(
                call_scoped(
                    req.as_object().unwrap(),
                    "fixture",
                    &paths,
                    |_| true,
                    |_| Ok(source.as_bytes().to_vec()),
                    local
                ),
                Err(REFUSED)
            );
        }
        for unsupported in [
            "pub(super) trait Shown {}",
            "pub(self) trait Shown {}",
            "pub(in crate) trait Shown {}",
            "pub (crate) trait Shown {}",
            "pub(crate) trait Shown { fn hidden(&self) {} }",
            "pub(crate) trait Shown {} fn other() {}",
        ] {
            assert_eq!(
                top_level_kind(unsupported, "Shown", true, true),
                None,
                "{unsupported}"
            );
        }
    }

    #[test]
    fn local_const_and_static_publish_only_declaration_facts() {
        let granted = paths(&["tests/fixture.rs"]);
        for (source, name, kind) in [
            (
                "// private fixture 🦀\r\n  pub const Count: u16 = 42;\r\n",
                "Count",
                "constant",
            ),
            (
                "/* private fixture 🐝 */ const Flag: bool = true;\n",
                "Flag",
                "constant",
            ),
            ("pub static Item: char = '雪';\n", "Item", "variable"),
            ("static RATE: f64 =\n    0.25;\n", "RATE", "variable"),
        ] {
            let args = json!({"workspace":"fixture","action":"symbol","symbol":name});
            let mut opens = 0;
            let outcome = call_scoped(
                args.as_object().unwrap(),
                "fixture",
                &granted,
                |_| true,
                |path| {
                    assert_eq!(path, "tests/fixture.rs");
                    opens += 1;
                    Ok(source.as_bytes().to_vec())
                },
                true,
            )
            .unwrap();
            assert_eq!(opens, 1);
            let matched = &outcome["structuredContent"]["definitions"][0];
            assert_eq!(matched["name"], name);
            assert_eq!(matched["kind"], kind);
            assert_eq!(matched["test"], true);
            assert_eq!(
                matched["sourceSha256"],
                format!("{:x}", Sha256::digest(source.as_bytes()))
            );
            assert!(!outcome.to_string().contains("private fixture"));
            assert!(!outcome.to_string().contains("雪"));
            assert!(!matched.as_object().unwrap().contains_key("value"));
            assert!(!matched.as_object().unwrap().contains_key("text"));
            assert_eq!(
                call_scoped(
                    args.as_object().unwrap(),
                    "fixture",
                    &granted,
                    |_| true,
                    |_| Ok(source.as_bytes().to_vec()),
                    false
                ),
                Err(REFUSED),
            );
        }
    }

    #[test]
    fn sole_crate_visible_scalar_alias_keeps_location_only_and_local_scope() {
        let path = "tests/fixture.rs";
        let grant = paths(&[path]);
        let hidden = paths(&["tests/.fixture.rs"]);
        let source = "/* omitted fixture 🐝 */ pub(crate) type Rate =\r\n   f64;\r\n";
        let args = json!({"workspace":"fixture","action":"symbol","symbol":"Rate"});
        let request = args.as_object().unwrap();
        let mut opens = 0;
        let response = call_scoped(
            request,
            "fixture",
            &grant,
            |_| true,
            |label| {
                assert_eq!(label, path);
                opens += 1;
                Ok(source.as_bytes().to_vec())
            },
            true,
        )
        .unwrap();
        assert_eq!(opens, 1);
        assert_eq!(
            response["structuredContent"]["definitions"],
            json!([{"name":"Rate","qualifiedName":"Rate","kind":"type","path":path,"language":"rust",
                "test":true,"line":1,"column":26,"endLine":2,"endColumn":8,
                "sourceSha256":format!("{:x}", Sha256::digest(source.as_bytes()))}]),
        );
        for marker in ["f64", "omitted fixture", "🐝", "pub(crate)"] {
            assert!(!response.to_string().contains(marker));
        }
        for (paths, local) in [(&grant, false), (&hidden, true)] {
            assert_eq!(
                call_scoped(
                    request,
                    "fixture",
                    paths,
                    |_| true,
                    |_| Ok(source.as_bytes().to_vec()),
                    local,
                ),
                Err(REFUSED),
            );
        }
        assert_eq!(
            top_level_kind("type Rate = f64; fn other() {}", "Rate", false, true),
            Some("type"),
        );
        for excluded in [
            "pub (crate) type Rate = f64;",
            "pub(crate ) type Rate = f64;",
            "pub(in crate) type Rate = f64;",
            "pub(super) type Rate = f64;",
            "pub(crate) type Rate<T> = f64;",
            "pub(crate) type Rate = ::core::primitive::f64;",
            "pub(crate) type Rate = r#f64;",
            "#[cfg(unknown)] pub(crate) type Rate = f64;",
            "pub(crate) type Rate = f64; fn sibling() {}",
            "pub(crate) type Rate = f64; type Rate = u32;",
            "pub(crate) type Rate = f64; struct f64;",
            "mod child { pub(crate) type Rate = f64; }",
        ] {
            assert_eq!(
                project_symbol("fixture", path, "Rate", excluded, true),
                Err(REFUSED),
                "{excluded}"
            );
        }
    }

    #[test]
    fn sole_crate_visible_scalars_keep_metadata_only_and_local_scope() {
        let path = "tests/fixture.rs";
        let grant = paths(&[path]);
        let hidden = paths(&["tests/.fixture.rs"]);
        for (source, name, kind, column, end_line, end_column) in [
            (
                "pub(crate) const COUNT: u16 = 4271u16;\n",
                "COUNT",
                "constant",
                1,
                1,
                39,
            ),
            (
                "/* inert fixture 🐝 */ pub(crate) static RATE: f64 =\r\n   0.25419f64;\r\n",
                "RATE",
                "variable",
                24,
                2,
                15,
            ),
        ] {
            let args = json!({"workspace":"fixture","action":"symbol","symbol":name});
            let request = args.as_object().unwrap();
            let mut opens = 0;
            let response = call_scoped(
                request,
                "fixture",
                &grant,
                |_| true,
                |label| {
                    assert_eq!(label, path);
                    opens += 1;
                    Ok(source.as_bytes().to_vec())
                },
                true,
            )
            .unwrap();
            assert_eq!(opens, 1);
            assert_eq!(
                response["structuredContent"]["definitions"],
                json!([{"name":name,"qualifiedName":name,"kind":kind,"path":path,"language":"rust",
                    "test":true,"line":1,"column":column,"endLine":end_line,"endColumn":end_column,
                    "sourceSha256":format!("{:x}", Sha256::digest(source.as_bytes()))}]),
            );
            for marker in ["4271u16", "0.25419f64", "inert fixture", "🐝", "pub(crate)"] {
                assert!(!response.to_string().contains(marker));
            }
            for (paths, local) in [(&grant, false), (&hidden, true)] {
                assert_eq!(
                    call_scoped(
                        request,
                        "fixture",
                        paths,
                        |_| true,
                        |_| Ok(source.as_bytes().to_vec()),
                        local,
                    ),
                    Err(REFUSED),
                );
            }
        }
    }

    #[test]
    fn local_scalar_groups_return_only_the_requested_declaration() {
        let granted = paths(&["src/fixture.rs"]);
        let fixture = (0..MAX_SCALAR_DECLARATIONS)
            .map(|i| format!("pub const FIELD_{i}: usize = {i}usize;\r\n"))
            .collect::<String>();
        for (name, line) in [("FIELD_0", 1), ("FIELD_7", 8)] {
            let args = json!({"workspace":"fixture","action":"symbol","symbol":name});
            let mut reads = 0;
            let answer = call_scoped(
                args.as_object().unwrap(),
                "fixture",
                &granted,
                |_| true,
                |path| {
                    assert_eq!(path, "src/fixture.rs");
                    reads += 1;
                    Ok(fixture.as_bytes().to_vec())
                },
                true,
            )
            .unwrap();
            assert_eq!(reads, 1);
            assert_eq!(answer["structuredContent"]["definitionCount"], 1);
            let row = &answer["structuredContent"]["definitions"][0];
            assert_eq!(row["name"], name);
            assert_eq!(row["line"], line);
            assert!(!answer.to_string().contains("FIELD_4"));
            assert!(!answer.to_string().contains("4usize"));
            assert_eq!(
                call_scoped(
                    args.as_object().unwrap(),
                    "fixture",
                    &granted,
                    |_| true,
                    |_| Ok(fixture.as_bytes().to_vec()),
                    false
                ),
                Err(REFUSED)
            );
        }
        for suffix in ["const FIELD_7: usize = 8;", "const NINTH: u8 = 1;"] {
            let joined = fixture.clone() + suffix;
            assert_eq!(top_level_kind(&joined, "FIELD_7", true, true), None);
        }
        for source in [
            "const KEY: u8 = 1; const OTHER: bool = true; const OTHER: bool = false;",
            "const KEY: u8 = 1; static mut SIDE: bool = true;",
            "const KEY: u8 = 1; #[cfg(unavailable)] const OTHER: u8 = 2;",
            "const KEY: u8 = 1; const OTHER: u8 = anyhow();",
            "const KEY: u8 = 1; const _: u8 = 2;",
            "const KEY: u8 = 1; mod adjacent;",
            "const KEY: u8 = 1; use external::Type;",
        ] {
            assert_eq!(top_level_kind(source, "KEY", true, true), None, "{source}");
        }
    }

    #[test]
    fn ambiguous_complex_or_runtime_value_declarations_stay_out_of_scope() {
        let granted = paths(&["src/fixture.rs"]);
        let args = json!({"workspace":"fixture","action":"symbol","symbol":"Key"});
        let hidden_grant = paths(&["src/.hidden.rs"]);
        assert_eq!(
            call_scoped(
                args.as_object().unwrap(),
                "fixture",
                &hidden_grant,
                |_| true,
                |_| Ok(b"const Key: u8 = 1;".to_vec()),
                true
            ),
            Err(REFUSED),
        );
        for source in [
            "static mut Key: u8 = 1;",
            "extern \"C\" { static Key: u8; }",
            "const Key: u8 = 1 + 1;",
            "const Key: i8 = -1;",
            "const Key: u8 = other();",
            "const Key: u8 = x!();",
            "#[cfg(unavailable)] const Key: u8 = 1;",
            "#![allow(non_upper_case_globals)] const Key: u8 = 1;",
            "pub(self) const Key: u8 = 1;",
            "pub(super) static Key: u8 = 1;",
            "pub(in crate) const Key: u8 = 1;",
            "pub (crate) static Key: u8 = 1;",
            "pub(crate ) const Key: u8 = 1;",
            "pub(crate) static mut Key: u8 = 1;",
            "pub(crate) const Key: u8 = 1; const SIDE: u8 = 2;",
            "const Key: u8 = 1; pub(crate) static SIDE: u8 = 2;",
            "pub(crate) const Key: u8 = 1; const Key: u8 = 2;",
            "mod child { pub(crate) const Key: u8 = 1; }",
            "const Key: String = \"do not return this literal\";",
            "const Key: u8 = 1i8;",
            "const Key: char = 1;",
            "const Key: u8 = 1; pub fn helper() {}",
            "mod n { const Key: u8 = 1; }",
            "const r#Key: u8 = 1;",
            "const Key: u8 = ",
        ] {
            assert_eq!(
                call_scoped(
                    args.as_object().unwrap(),
                    "fixture",
                    &granted,
                    |_| true,
                    |_| Ok(source.as_bytes().to_vec()),
                    true
                ),
                Err(REFUSED),
                "{source}",
            );
        }
    }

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
