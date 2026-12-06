//! The published semantic search's exact-symbol signal, limited to one
//! explicitly selected already-granted Rust file. No search index or ranking.
use crate::{released_read, released_search, released_symbol};
use serde_json::{Map, Value, json};
use std::{collections::BTreeSet, io};

pub(crate) const ACTION: &str = "semantic";
const MAX_QUERY: usize = 64;
const MAX_HEADER: usize = 180;
const MAX_BYTES: usize = 16 * 1024;
const REFUSED: &str = "Exact-symbol search unavailable. Select the sole granted Rust file and one exact simple function with a bounded one-line declaration header.";

fn approved(path: &str) -> bool {
    released_read::ordinary(path)
        && released_search::literal_file_selector(path)
        && path.ends_with(".rs")
        && !path.split('/').any(|piece| {
            piece.starts_with('.')
                || piece
                    .to_ascii_lowercase()
                    .split(['-', '_', '.'])
                    .any(|word| {
                        matches!(
                            word,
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
    released_symbol::advertises(paths, approved)
}

pub(crate) fn tool(mut base: Value) -> Value {
    let old = base["inputSchema"].clone();
    let description = base["description"].as_str().unwrap_or_default().replace(
        "regular expression, semantic search, command",
        "regular expression, command",
    );
    base["description"] = json!(format!(
        "{description} semantic is a local exact-symbol subset for the sole granted Rust file. Supply its exact pathPrefix, language rust, and one simple lowercase function name as query. Only the bounded one-line fn, pub fn, or pub(crate) fn declaration header (with optional async) is returned; no body, fuzzy matching, index, providers, graph, or repository-wide ranking."
    ));
    let mut fields = old["properties"].clone();
    fields["action"]["enum"] = json!(["text", ACTION]);
    fields["query"] =
        json!({"type":"string","minLength":3,"maxLength":MAX_QUERY,"pattern":"^[a-z][a-z0-9]*$"});
    fields["pathPrefix"] = json!({"type":"string","minLength":1,"maxLength":240,"description":"Must be the exact sole granted file, not a directory prefix."});
    fields["language"] = json!({"type":"string","const":"rust"});
    let semantic_schema = json!({
        "type":"object","additionalProperties":false,"required":["workspace","action","query","language","pathPrefix"],
        "properties":{
            "workspace":fields["workspace"],
            "action":{"type":"string","const":ACTION},
            "query":fields["query"],"pathPrefix":fields["pathPrefix"],"language":fields["language"],
            "maxResults":{"type":"number","minimum":1,"maximum":100},
            "maxBytes":{"type":"number","minimum":1000,"maximum":MAX_BYTES}
        }
    });
    base["inputSchema"] = json!({
        "type":"object","required":["workspace"],"properties":fields,"additionalProperties":false,
        "allOf":[{"if":{"required":["action"],"properties":{"action":{"const":ACTION}}},
                  "then":semantic_schema,"else":old}]
    });
    base
}

fn query(value: &str) -> bool {
    (3..=MAX_QUERY).contains(&value.len())
        && value.as_bytes()[0].is_ascii_lowercase()
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

// Recognize only a shallow list of ordinary type-parameter names. The caller
// already requires a unique, parsed top-level function at this exact line.
// Do not consume bounds, defaults, attributes, lifetimes or const parameters.
fn parameters_follow_name(tail: &str) -> bool {
    if tail.starts_with('(') {
        return true;
    }
    let Some((names, args)) = tail.strip_prefix('<').and_then(|s| s.split_once('>')) else {
        return false;
    };
    if !args.starts_with('(') {
        return false;
    }
    let mut seen = BTreeSet::new();
    names.split(',').all(|piece| {
        let name = piece.trim_matches([' ', '\t']);
        !name.is_empty()
            && name.len() <= 32
            && name.as_bytes()[0].is_ascii_uppercase()
            && name.bytes().all(|b| b.is_ascii_alphanumeric())
            && seen.len() < 4
            && seen.insert(name)
    })
}

// A return ending in `>` is new. Require the *entire* return to be an
// ordinary path type, not a bound, expression, qualified associated type,
// or trailing where clause. No item, import, or type is resolved.
fn simple_path_type(ty: &syn::Type, depth: usize) -> bool {
    if depth > 3 {
        return false;
    }
    if let syn::Type::Tuple(tuple) = ty {
        return depth != 0 && tuple.elems.is_empty();
    }
    let syn::Type::Path(p) = ty else { return false };
    if p.qself.is_some() || p.path.leading_colon.is_some() || p.path.segments.len() > 5 {
        return false;
    }
    p.path.segments.iter().enumerate().all(|(i, seg)| {
        match &seg.arguments {
        syn::PathArguments::None => true,
        syn::PathArguments::AngleBracketed(params) => {
            i + 1 == p.path.segments.len()
                && params.colon2_token.is_none()
                && !params.args.is_empty()
                && params.args.len() <= 4
                && params.args.iter().all(|arg| {
                    matches!(arg, syn::GenericArgument::Type(t) if simple_path_type(t, depth + 1))
                })
        }
        syn::PathArguments::Parenthesized(_) => false,
    }
    })
}

fn generic_return(sig: &str) -> bool {
    if !sig.ends_with('>') {
        return false;
    }
    sig.split_once("->")
        .and_then(|(_, suffix)| syn::parse_str::<syn::Type>(suffix.trim()).ok())
        .is_some_and(|ty| simple_path_type(&ty, 0))
}

fn header<'a>(source: &'a str, line: usize, query: &str) -> Option<&'a str> {
    let first = source.split('\n').nth(line.checked_sub(1)?)?;
    let row = first
        .strip_suffix('\r')
        .unwrap_or(first)
        .trim_matches([' ', '\t']);
    let declaration = row
        .strip_prefix("pub(crate) ")
        .or_else(|| row.strip_prefix("pub "))
        .unwrap_or(row);
    let name = declaration
        .strip_prefix("async ")
        .unwrap_or(declaration)
        .strip_prefix("fn ")?;
    if !parameters_follow_name(name.strip_prefix(query)?) {
        return None;
    }
    let sig = row.strip_suffix('{')?;
    (row.len() <= MAX_HEADER
        && (sig
            .trim_end()
            .ends_with(|c: char| c == ')' || c.is_ascii_alphanumeric() || c == '_')
            || generic_return(sig.trim_end()))
        && sig
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" _\t(),:<>&[]-".contains(&b)))
    .then_some(row)
}

pub(crate) fn call(
    args: &Map<String, Value>,
    workspace: &str,
    paths: &BTreeSet<String>,
    read: impl FnOnce(&str) -> io::Result<Vec<u8>>,
) -> Result<Value, &'static str> {
    if args.keys().any(|k| {
        !matches!(
            k.as_str(),
            "workspace"
                | "action"
                | "query"
                | "language"
                | "pathPrefix"
                | "maxResults"
                | "maxBytes"
        )
    }) || args.get("workspace").and_then(Value::as_str) != Some(workspace)
        || args.get("action").and_then(Value::as_str) != Some(ACTION)
        || args.get("language").and_then(Value::as_str) != Some("rust")
        || args
            .get("maxResults")
            .is_some_and(|v| !v.as_f64().is_some_and(|n| (1.0..=100.0).contains(&n)))
    {
        return Err(REFUSED);
    }
    let q = args
        .get("query")
        .and_then(Value::as_str)
        .filter(|q| query(q))
        .ok_or(REFUSED)?;
    let path = released_symbol::path_subject(paths, approved).ok_or(REFUSED)?;
    if args.get("pathPrefix").and_then(Value::as_str) != Some(path) {
        return Err(REFUSED);
    }
    let budget = args
        .get("maxBytes")
        .map_or(Some(MAX_BYTES as f64), Value::as_f64)
        .filter(|n| (1000.0..=MAX_BYTES as f64).contains(n))
        .ok_or(REFUSED)?
        .floor() as usize;
    // Reuse the existing checked complete parser and top-level uniqueness gate.
    // Both coordinates and preview come from one small stable file snapshot.
    let mut snapshot = None;
    let symbol_args = json!({"workspace":workspace,"action":"symbol","symbol":q});
    let found = released_symbol::call(
        symbol_args.as_object().ok_or(REFUSED)?,
        workspace,
        paths,
        approved,
        |p| {
            let bytes = read(p)?;
            if bytes.len() as u64 > released_symbol::MAX_FILE_BYTES {
                return Err(io::Error::other("Oversize checked Rust source."));
            }
            snapshot = Some(bytes.clone());
            Ok(bytes)
        },
    )
    .map_err(|_| REFUSED)?;
    let row = &found["structuredContent"]["definitions"][0];
    if row["kind"].as_str() != Some("function") {
        return Err(REFUSED);
    }
    let line = row["line"]
        .as_u64()
        .and_then(|v| usize::try_from(v).ok())
        .ok_or(REFUSED)?;
    let snapshot = snapshot.ok_or(REFUSED)?;
    let source = std::str::from_utf8(&snapshot).map_err(|_| REFUSED)?;
    let snippet = header(source, line, q).ok_or(REFUSED)?;
    let results = json!([{
        "path":path,"language":"rust","test":row["test"],
        "reasons":[format!("exact-symbol:{q}")],
        "snippets":[{"line":line,"text":snippet}],
        "declaration":{"name":q,"kind":"function","line":line,"column":row["column"],"sourceSha256":row["sourceSha256"]}
    }]);
    if serde_json::to_vec(&results).map_err(|_| REFUSED)?.len() > budget {
        return Err(REFUSED);
    }
    Ok(json!({
        "isError":false,
        "content":[{"type":"text","text":"Exact declaration header from the single granted Rust file. Only the declaration header is returned; no other files are read."}],
        "structuredContent":{
            "ok":true,"workspace":workspace,"action":ACTION,"query":q,
            "strategy":"scoped-exact-symbol-syntax","neuralEmbeddings":false,
            "coverage":"explicitSingleRustFileGrant","completeRepositoryEvidence":false,
            "semanticResolution":false,"rankingPerformed":false,"sourceBodyReturned":false,
            "resultCount":1,"truncated":false,"results":results,
            "next":"Use the declaration location to review the already-granted file. No repository-wide ranking was performed."
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_supported_header_and_no_body_or_comments() {
        let line = "pub fn calibrate(amount: u8) -> u8 {";
        assert_eq!(header(line, 1, "calibrate"), Some(line));
        assert_eq!(
            header(&format!("  {line}\r\n    amount"), 1, "calibrate"),
            Some(line)
        );
        for row in [
            "fn calibrate() { secret() }",
            "fn calibrate() { // comment",
            "fn calibrate(txt: &'static str) {",
            "fn calibrate() { fn body() {",
            "pub fn calibrateother() {",
            "// fn calibrate() {",
            "fn calibrate() { }",
        ] {
            assert_eq!(header(row, 1, "calibrate"), None, "{row}");
        }
    }
    #[test]
    fn only_the_bounded_one_line_async_header_is_visible() {
        for line in [
            "async fn fetch() -> u8 {",
            "pub async fn fetch<T>(value: T) -> Result<T, Error> {",
            "pub(crate) async fn fetch() -> Vec<u8> {",
        ] {
            assert_eq!(header(line, 1, "fetch"), Some(line));
        }
        for line in [
            "async unsafe fn fetch() {",
            "pub(in crate::foo) async fn fetch() {",
            "pub(crate) async const fn fetch() {",
            "pub async fn fetch<T>(value: T) -> T { value }",
            "async fn fetch() { // body comment",
            "async fn fetch(\narg: u8) -> u8 {",
        ] {
            assert!(header(line, 1, "fetch").is_none(), "{line}");
        }
    }

    #[test]
    fn generic_return_is_a_bounded_non_resolved_path_type() {
        for line in [
            "fn load() -> Result<(), Error> {",
            "pub fn list<T>() -> Vec<T> {",
            "pub(crate) fn nested() -> std::result::Result<Vec<u8>, std::io::Error> {",
        ] {
            let name = line
                .split("fn ")
                .nth(1)
                .unwrap()
                .split(['<', '('])
                .next()
                .unwrap();
            assert_eq!(header(line, 1, name), Some(line));
        }
        for tail in [
            "impl Iterator<Item = u8>",
            "Box<dyn Send>",
            "Array<u8, 3>",
            "Vec<&T>",
            "Vec<Outer<A<B<C<D>>>>>",
            "Vec<<T as Trait>::Item>",
            "Vec<T> where T: Into<U>",
            "Vec<(u8, u8)>",
            "Vec<fn() -> u8>",
            "Vec<UP<X>::Name>",
            "A<B,C,D,E,F>",
        ] {
            assert!(!generic_return(&format!("fn load() -> {tail}")), "{tail}");
        }
        assert!(header("fn load() -> Vec<u8> { // source comment", 1, "load").is_none());
        assert!(header("fn load() -> Vec<u8> { vec![] }", 1, "load").is_none());
    }

    #[test]
    fn generic_header_is_still_a_single_body_free_declaration() {
        for row in [
            "fn keep<T>(value: T) -> T {",
            "pub fn choose<Left, Right>(a: Left, b: Right) -> Right {",
            "pub(crate) fn select<A, B,C,D>(a: A, b: B, c: C, d: D) -> A {",
        ] {
            let name = row.split("fn ").nth(1).unwrap().split('<').next().unwrap();
            assert_eq!(header(row, 1, name), Some(row));
        }
        for tail in [
            "<>(",
            "<T: Copy>(",
            "<'a>(",
            "<const N: usize>(",
            "<T=u8>(",
            "<T,T>(",
            "<A,B,C,D,E>(",
            "<T,>(",
            "<#[cfg(yes)] T>(",
            "<T>where(",
            "<lower>(",
            "<T>>(",
        ] {
            assert!(!parameters_follow_name(tail), "{tail}");
        }
        assert_eq!(header("fn keep<T>(x: T) -> T { x }", 1, "keep"), None);
        assert_eq!(header("fn keep<T>(x: T) -> T { // x", 1, "keep"), None);
    }

    #[test]
    fn crate_visible_header_uses_the_same_exact_snapshot_and_redaction() {
        let label = "tests/scale.rs";
        let paths = BTreeSet::from([label.into()]);
        let req = json!({"workspace":"w","action":ACTION,"query":"calibrate",
                         "language":"rust","pathPrefix":label,"maxResults":1,"maxBytes":1000});
        let line = "pub(crate) fn calibrate(amount: u8) -> u8 {";
        let source =
            format!("// private comment 🦀\r\n  {line}\r\n    1 // private body\r\n}}\r\n");
        let mut reads = 0;
        let response = call(req.as_object().unwrap(), "w", &paths, |read| {
            assert_eq!(read, label);
            reads += 1;
            Ok(source.as_bytes().to_vec())
        })
        .unwrap();
        assert_eq!(reads, 1);
        let data = &response["structuredContent"];
        assert_eq!(data["sourceBodyReturned"], false);
        let row = &data["results"][0];
        assert_eq!(row["test"], true);
        assert_eq!(row["path"], label);
        assert_eq!(row["declaration"]["column"], 3);
        assert_eq!(row["snippets"], json!([{"line": 2, "text":line}]));
        assert!(!response.to_string().contains("private "));
        for rejected in [
            "pub(super) fn calibrate() {",
            "pub(self) fn calibrate() {",
            "pub(in crate::tool) fn calibrate() {",
            "pub(crate) fn calibrate() { // private",
            "pub(crate) fn calibrate() { body() }",
            "pub(crate) fn calibrate() { other() {",
            "pub(crate) fn calibrateother() {",
        ] {
            assert_eq!(header(rejected, 1, "calibrate"), None, "{rejected}");
        }
    }

    #[test]
    fn real_checked_parser_returns_header_and_ignores_lexical_decoy() {
        let p = BTreeSet::from(["src/cal.rs".into()]);
        let req = json!({"workspace":"w","action":ACTION,"query":"calibrate","language":"rust","pathPrefix":"src/cal.rs"});
        let src = b"// calibrate lexical decoy
pub fn calibrate(num: u8) -> u8 {
    num
}
";
        let r = call(req.as_object().unwrap(), "w", &p, |_| Ok(src.to_vec())).unwrap();
        assert_eq!(
            r["structuredContent"]["results"][0]["snippets"],
            json!([{
                "line":2, "text":"pub fn calibrate(num: u8) -> u8 {"
            }])
        );
        let no_fn = b"// calibrate only a comment
fn other() { }
";
        assert_eq!(
            call(req.as_object().unwrap(), "w", &p, |_| Ok(no_fn.to_vec())),
            Err(REFUSED)
        );
    }

    #[test]
    fn ordinary_query_and_malformed_scope_guards() {
        for q in ["has_space", "Return", "hi", "or|else", "öther"] {
            assert!(!query(q));
        }
        assert!(query("calibrate"));
        let p = BTreeSet::from(["src/cal.rs".into()]);
        for r in [
            json!({"workspace":"other","action":ACTION,"query":"calibrate","language":"rust","pathPrefix":"src/cal.rs"}),
            json!({"workspace":"w","action":ACTION,"query":"calibrate","language":"rust","pathPrefix":"src/"}),
            json!({"workspace":"w","action":ACTION,"query":"calibrate","language":"rust","pathPrefix":"src/cal.rs","maxBytes":999}),
        ] {
            assert_eq!(
                call(r.as_object().unwrap(), "w", &p, |_| panic!(
                    "scope denied first"
                )),
                Err(REFUSED)
            );
        }
    }
}
