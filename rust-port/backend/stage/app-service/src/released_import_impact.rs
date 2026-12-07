//! A positive, direct, literal JavaScript or TypeScript dependency edge inside
//! two already granted sibling files. No caller path lookup, module resolver, or index.
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

pub(crate) const ACTION: &str = "impact";
pub(crate) const NAME: &str = "relai_inspect";
pub(crate) const FILE_CAP: u64 = 16 * 1024;
pub(crate) const PREFIX_CAP: usize = 512;
const TS_REFUSED: &str = "Direct TypeScript import impact unavailable. Select one seed from a pregranted sibling .ts pair with one complete first-line literal named, default, namespace, or side-effect import or a literal named or star re-export.";
const REFUSED: &str = "Direct import impact unavailable. Select one seed from a pregranted sibling JavaScript pair with an evidenced first-line literal import.";

pub(crate) fn names(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

pub(crate) fn ordinary(path: &str) -> bool {
    names(path)
        .1
        .strip_suffix(".js")
        .is_some_and(|stem| !stem.is_empty())
        && ordinary_location(path)
}

fn ordinary_typescript(path: &str) -> bool {
    let leaf = names(path).1;
    leaf.strip_suffix(".ts")
        .is_some_and(|stem| !stem.is_empty())
        && !leaf.to_ascii_lowercase().ends_with(".d.ts")
        && ordinary_location(path)
}

fn ordinary_location(path: &str) -> bool {
    path.len() <= 160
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
}

pub(crate) fn advertises(paths: &BTreeSet<String>) -> bool {
    sibling_pair(paths, ordinary)
}

pub(crate) fn advertises_typescript(paths: &BTreeSet<String>) -> bool {
    sibling_pair(paths, ordinary_typescript)
}

fn sibling_pair(paths: &BTreeSet<String>, eligible: fn(&str) -> bool) -> bool {
    paths.len() == 2
        && paths.iter().all(|p| eligible(p))
        && names(paths.first().expect("two paths")).0 == names(paths.last().expect("two paths")).0
}

pub(crate) fn tool(architecture: Option<Value>) -> Value {
    let impact_description = concat!(
        "impact: report one direct first-line named ESM import (one binding, optionally renamed with as) from the exact pregranted sibling JavaScript file. Supply one granted seed in paths and maxDepth:1. No transitive resolution, graph, execution, or source excerpts.",
        " Also recognizes one explicit first-line named re-export (one binding, optionally renamed with as) of the same exact pregranted sibling.",
        " Also recognizes a single first-line default import of the same exact pregranted sibling, with a terminating semicolon.",
        " Also recognizes a single first-line namespace import of the same exact pregranted sibling, with a terminating semicolon.",
        " Also recognizes a complete first-line side-effect import of the same exact pregranted sibling; it reports a file edge without running any code.",
        " A complete first-line star re-export, with or without a namespace name, reports only the direct file edge; individual exports are not resolved.",
    );
    impact_tool(architecture, impact_description)
}

pub(crate) fn typescript_tool(architecture: Option<Value>) -> Value {
    impact_tool(
        architecture,
        "impact: report one direct first-line named ESM import (one to four distinct value bindings, optionally renamed with as), default import, or namespace import from the exact pregranted sibling .ts file. A mixed default-and-named import accepts one default and up to three distinct named value bindings. A mixed default-and-namespace import accepts two distinct local bindings and reports no namespace members. Also recognizes a first-line side-effect import as a file dependency without executing it. A named re-export (one to four distinct value bindings, optionally renamed with as) or a plain or namespace star re-export reports only a direct file dependency, not exported members. A named import may instead start with an opening brace on line one, one named value per following line, and the exact source clause on the closing line. Require the literal .ts suffix, a terminating semicolon, one granted seed in paths and maxDepth:1. No type-only imports or re-exports, module resolution, graph, execution, or source excerpts.",
    )
}

fn impact_tool(architecture: Option<Value>, impact_description: &str) -> Value {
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

fn source_clause<'a>(line: &'a [u8], target_leaf: &str, statement: &str) -> Option<&'a str> {
    let line = std::str::from_utf8(line).ok()?;
    // First-line static source clause, followed by the exact literal sibling.
    // The raw brace clause is not yet admitted as a binding.
    let open = keyword(trim(line), statement)?.strip_prefix('{')?;
    let (binding, after) = open.split_once('}')?;
    (literal_sibling_target(after)? == target_leaf).then_some(trim(binding))
}

fn literal_sibling_target(tail: &str) -> Option<&str> {
    terminated_sibling_name(keyword(trim(tail), "from")?)
}

fn terminated_sibling_name(specifier: &str) -> Option<&str> {
    let rest = trim(specifier.strip_suffix(';')?);
    let quote = rest.chars().next().filter(|q| matches!(q, '\'' | '"'))?;
    rest.strip_prefix(quote)?
        .strip_suffix(quote)?
        .strip_prefix("./")
}

pub(crate) fn named_literal<'a>(line: &'a [u8], target_leaf: &str) -> Option<&'a str> {
    // Related-export navigation requires a simple unchanged binding.
    source_clause(line, target_leaf, "import").filter(|binding| identifier(binding))
}

fn literal_match(line: &[u8], target_leaf: &str) -> bool {
    source_clause(line, target_leaf, "import").is_some_and(single_named_binding)
}

fn typescript_named_import_match(line: &[u8], target_leaf: &str) -> bool {
    typescript_named_clause(line, target_leaf, "import")
}

fn typescript_named_clause(line: &[u8], target_leaf: &str, statement: &str) -> bool {
    source_clause(line, target_leaf, statement).is_some_and(|binding| {
        !matches!(binding.split([' ', '\t']).next(), Some("type")) && single_named_binding(binding)
    })
}

fn typescript_grouped_named_clause(line: &[u8], target_leaf: &str, statement: &str) -> bool {
    let Some(clause) = source_clause(line, target_leaf, statement) else {
        return false;
    };
    typescript_named_value_list(clause, 2, None)
}

fn typescript_named_value_list(clause: &str, min_named: usize, default_local: Option<&str>) -> bool {
    let clause = clause.strip_suffix(',').unwrap_or(clause);
    let mut originals = BTreeSet::new();
    let mut locals = BTreeSet::new();
    locals.extend(default_local);
    let max_named = 4 - usize::from(default_local.is_some());
    for binding in clause.split(',') {
        let mut words = binding.split([' ', '\t']).filter(|word| !word.is_empty());
        let (original, local) = match (words.next(), words.next(), words.next(), words.next()) {
            (Some(original), None, None, None) => (original, original),
            (Some(original), Some("as"), Some(local), None) => (original, local),
            _ => return false,
        };
        if originals.len() == max_named
            || original == "type"
            || !identifier(original)
            || !identifier(local)
            || !originals.insert(original)
            || !locals.insert(local)
        {
            return false;
        }
    }
    // A list of bindings supplies just one file edge. Do not expose the
    // lexical names, resolve bindings, or change what Related can report.
    originals.len() >= min_named
}

fn typescript_default_and_named_import(line: &[u8], target_leaf: &str) -> bool {
    let Some((local, tail)) = std::str::from_utf8(line)
        .ok()
        .and_then(|line| keyword(trim(line), "import"))
        .and_then(|clause| clause.split_once(','))
    else {
        return false;
    };
    let local = trim(local);
    if local == "type" || !identifier(local) {
        return false;
    }
    let Some((bindings, rest)) = trim(tail).strip_prefix('{').and_then(|tail| tail.split_once('}'))
    else {
        return false;
    };
    literal_sibling_target(rest) == Some(target_leaf)
        && typescript_named_value_list(trim(bindings), 1, Some(local))
}

fn typescript_default_and_namespace_import(line: &[u8], target_leaf: &str) -> bool {
    let Some((default_local, namespace_local, source)) = std::str::from_utf8(line)
        .ok()
        .and_then(|line| keyword(trim(line), "import"))
        .and_then(|clause| clause.split_once(','))
        .and_then(|(default_local, clause)| {
            let (namespace_local, source) = keyword(keyword(trim(clause), "*")?, "as")?
                .split_once([' ', '\t'])?;
            Some((trim(default_local), namespace_local, source))
        })
    else {
        return false;
    };
    // Both lexical names stay local to this check. No namespace member or
    // default export is resolved by the direct file-edge receipt.
    default_local != "type"
        && default_local != namespace_local
        && identifier(default_local)
        && identifier(namespace_local)
        && literal_sibling_target(source) == Some(target_leaf)
}

fn default_import_match(line: &[u8], target_leaf: &str) -> bool {
    let Some((binding, tail)) = std::str::from_utf8(line)
        .ok()
        .and_then(|line| keyword(trim(line), "import"))
        .and_then(|clause| clause.split_once([' ', '\t']))
    else {
        return false;
    };
    // Exactly one local identifier. A mixed import, ambiguity or an
    // unterminated line is not a verified lexical dependency receipt.
    identifier(binding) && literal_sibling_target(tail) == Some(target_leaf)
}

fn namespace_import_match(line: &[u8], target_leaf: &str) -> bool {
    let Some((binding, tail)) = std::str::from_utf8(line)
        .ok()
        .and_then(|line| keyword(trim(line), "import"))
        .and_then(|clause| keyword(clause, "*"))
        .and_then(|clause| keyword(clause, "as"))
        .and_then(|clause| clause.split_once([' ', '\t']))
    else {
        return false;
    };
    // A lone namespace binding evidences only the same literal file edge.
    // It does not resolve the namespace or any of its members.
    identifier(binding) && literal_sibling_target(tail) == Some(target_leaf)
}

// Recognize only a complete static statement on line one. A default or
// namespace import proves a file edge, not a binding or a namespace member.
// A side-effect import records the same kind of edge without evaluating it.
fn typescript_import_observation(line: &[u8], target_leaf: &str) -> Option<&'static str> {
    let clause = keyword(trim(std::str::from_utf8(line).ok()?), "import")?;
    if keyword(clause, "type").is_some() {
        return None;
    }
    if typescript_named_import_match(line, target_leaf) {
        Some("firstLineLiteralTypeScriptNamedImport")
    } else if typescript_grouped_named_clause(line, target_leaf, "import") {
        Some("firstLineLiteralTypeScriptGroupedNamedImport")
    } else if typescript_default_and_named_import(line, target_leaf) {
        Some("firstLineLiteralTypeScriptDefaultAndNamedImport")
    } else if typescript_default_and_namespace_import(line, target_leaf) {
        Some("firstLineLiteralTypeScriptDefaultAndNamespaceImport")
    } else if default_import_match(line, target_leaf) {
        Some("firstLineLiteralTypeScriptDefaultImport")
    } else if namespace_import_match(line, target_leaf) {
        Some("firstLineLiteralTypeScriptNamespaceImport")
    } else if side_effect_import_match(line, target_leaf) {
        Some("firstLineLiteralTypeScriptSideEffectImport")
    } else {
        None
    }
}

fn side_effect_import_match(line: &[u8], target_leaf: &str) -> bool {
    // Only the quoted sibling and explicit terminator are allowed after
    // `import`: this never loads or evaluates the imported module.
    std::str::from_utf8(line)
        .ok()
        .and_then(|line| keyword(trim(line), "import"))
        .and_then(terminated_sibling_name)
        == Some(target_leaf)
}

fn reexport_match(line: &[u8], target_leaf: &str) -> bool {
    source_clause(line, target_leaf, "export").is_some_and(single_named_binding)
}

// Classify the first line only. A star re-export forms a file edge even
// when the set of exported members is unknown. Never enumerate that set.
fn star_reexport_match(line: &[u8], target_leaf: &str) -> bool {
    let Some(tail) = std::str::from_utf8(line)
        .ok()
        .and_then(|line| keyword(trim(line), "export"))
        .and_then(|clause| keyword(clause, "*"))
    else {
        return false;
    };
    let tail = match keyword(tail, "as") {
        Some(named) => match named.split_once([' ', '\t']) {
            Some((binding, rest)) if identifier(binding) => rest,
            _ => return false,
        },
        None => tail,
    };
    literal_sibling_target(tail) == Some(target_leaf)
}

fn single_named_binding(clause: &str) -> bool {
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

fn static_first_line(prefix: &[u8]) -> &[u8] {
    if let Some(index) = prefix.iter().position(|byte| *byte == b'\n') {
        let line = &prefix[..index];
        line.strip_suffix(b"\r").unwrap_or(line)
    } else {
        prefix
    }
}

fn typescript_multiline_named_import(prefix: &[u8], target_leaf: &str) -> bool {
    if prefix.len() > PREFIX_CAP {
        return false;
    }
    let Ok(prefix) = std::str::from_utf8(prefix) else { return false; };
    let mut lines = prefix.lines();
    if lines.next().map(trim).and_then(|open| keyword(open, "import")) != Some("{") {
        return false;
    }
    let mut names = String::new();
    let mut count = 0;
    let mut after_comma = false;
    for raw in lines.take(5) {
        let line = trim(raw);
        if let Some(close) = line.strip_prefix('}') {
            return count > 0
                && literal_sibling_target(close) == Some(target_leaf)
                && typescript_named_value_list(&names, 1, None);
        }
        let name = trim(line.strip_suffix(',').unwrap_or(line));
        if count == 4 || (count != 0 && !after_comma) || name.is_empty() || name.contains(',') {
            return false;
        }
        if count != 0 {
            names.push(',');
        }
        names.push_str(name);
        count += 1;
        after_comma = line.ends_with(',');
    }
    false
}

pub(crate) fn typescript_grouped_import_location(
    prefix: &[u8],
    target_leaf: &str,
    symbol: &str,
) -> Option<u32> {
    let original = |entry: &str| trim(entry).split([' ', '\t']).next() == Some(symbol);
    if let Some(clause) = source_clause(static_first_line(prefix), target_leaf, "import")
        .filter(|clause| typescript_named_value_list(clause, 2, None))
    {
        return clause.split(',').any(original).then_some(1);
    }
    if !typescript_multiline_named_import(prefix, target_leaf) {
        return None;
    }
    // The complete bounded statement and literal target were checked above.
    // Only surface the original name's line; tolerate no alias substitution.
    let prefix = std::str::from_utf8(prefix).ok()?;
    let mut entries = prefix.lines().enumerate().skip(1)
        .take_while(|(_, line)| !trim(line).starts_with('}'));
    if entries.clone().take(2).count() < 2 {
        return None;
    }
    entries.find(|(_, line)| original(trim(line).strip_suffix(',').unwrap_or(trim(line))))
        .map(|(index, _)| (index + 1) as u32)
}

pub(crate) fn call(
    args: &Map<String, Value>,
    workspace: &str,
    paths: &BTreeSet<String>,
    mut stable_seed: impl FnMut(&str) -> bool,
    mut static_prefix: impl FnMut(&str) -> Option<Vec<u8>>,
) -> Result<Value, &'static str> {
    let typescript = advertises_typescript(paths);
    let refused = if typescript { TS_REFUSED } else { REFUSED };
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
        || (!typescript && !advertises(paths))
    {
        return Err(refused);
    }
    let seed = args
        .get("paths")
        .and_then(Value::as_array)
        .and_then(|p| match p.as_slice() {
            [value] => value.as_str().filter(|path| paths.contains(*path)),
            _ => None,
        })
        .ok_or(refused)?;
    // The request and import do not resolve or open a derived path: both
    // callbacks only receive existing immutable exact grant members.
    let importer = paths.iter().find(|p| *p != seed).ok_or(refused)?;
    if !stable_seed(seed) {
        return Err(refused);
    }
    let prefix = static_prefix(importer).ok_or(refused)?;
    let header = static_first_line(&prefix);
    let leaf = names(seed).1;
    let (observation, test_basis, summary, next) = if typescript && typescript_grouped_named_clause(&header, leaf, "export") {
        (
            "firstLineLiteralTypeScriptGroupedNamedReexport",
            "reexporterFilenameOnly",
            "One direct literal TypeScript grouped named re-export in the exact granted file pair. Its exported bindings were not resolved.",
            "Review the direct file dependency. No exported members or transitive relationships were resolved.",
        )
    } else if typescript && typescript_named_clause(&header, leaf, "export") {
        (
            "firstLineLiteralTypeScriptNamedReexport",
            "reexporterFilenameOnly",
            "One direct literal TypeScript named re-export in the exact granted file pair. Its exported binding was not resolved.",
            "Review the direct file dependency. No exported members or transitive relationships were resolved.",
        )
    } else if typescript && star_reexport_match(&header, leaf) {
        (
            "firstLineLiteralTypeScriptStarReexport",
            "reexporterFilenameOnly",
            "One direct literal TypeScript star re-export in the exact granted file pair. Its exported members were not inspected.",
            "Review the direct file dependency. No exported members or transitive relationships were resolved.",
        )
    } else if typescript {
        let observation = typescript_import_observation(header, leaf)
            .or_else(|| typescript_multiline_named_import(&prefix, leaf)
                .then_some("multilineLiteralTypeScriptNamedImport"))
            .ok_or(refused)?;
        (
            observation,
            "importerFilenameOnly",
            "One direct literal TypeScript import in the exact granted file pair. Use this as a review hint, not full project impact.",
            "Review the direct file dependency. Type checking, module resolution, and runtime relationships were not performed.",
        )
    } else if literal_match(&header, leaf) {
        (
            "firstLineLiteralNamedImport",
            "importerFilenameOnly",
            "One direct literal import in the exact granted file pair. Use this as a review hint, not full project impact.",
            "Review the shown direct import. No other files or runtime relationships were inspected.",
        )
    } else if default_import_match(&header, leaf) {
        (
            "firstLineLiteralDefaultImport",
            "importerFilenameOnly",
            "One direct literal default import in the exact granted file pair. Use this as a review hint, not full project impact.",
            "Review the shown direct default import. No other files or runtime relationships were inspected.",
        )
    } else if namespace_import_match(&header, leaf) {
        (
            "firstLineLiteralNamespaceImport",
            "importerFilenameOnly",
            "One direct literal namespace import in the exact granted file pair. Use this as a review hint, not full project impact.",
            "Review the shown direct namespace import. No other files or runtime relationships were inspected.",
        )
    } else if side_effect_import_match(&header, leaf) {
        (
            "firstLineLiteralSideEffectImport",
            "importerFilenameOnly",
            "One direct literal side-effect import in the exact granted file pair. Use this as a review hint, not full project impact.",
            "Review the shown direct side-effect import. No other files or runtime relationships were inspected.",
        )
    } else if reexport_match(&header, leaf) {
        (
            "firstLineLiteralNamedReexport",
            "reexporterFilenameOnly",
            "One direct literal re-export in the exact granted file pair. Use this as a review hint, not full project impact.",
            "Review the shown direct re-export. No other files or runtime relationships were inspected.",
        )
    } else if star_reexport_match(&header, leaf) {
        (
            "firstLineLiteralStarReexport",
            "reexporterFilenameOnly",
            "One direct literal star re-export in the exact granted file pair. Its exported members were not inspected.",
            "Review the direct file dependency. No exported members or transitive relationships were resolved.",
        )
    } else {
        return Err(refused);
    };
    Ok(json!({"isError":false,
      "content":[{"type":"text","text":summary}],
      "structuredContent":{
        "ok":true,"workspace":workspace,"action":ACTION,
        "seeds":[seed],"maxDepth":1,"impactedPaths":[
          {"path":seed,"depth":0,"reason":"seed"},
          {"path":importer,"depth":1,"reason":format!("imports:{seed}")}],
        "impactedPathCount":2,"importEdges":[{"from":importer,"to":seed}],
        "affectedTests":if test_name(importer) {vec![importer]} else {Vec::new()},"truncated":false,
        "coverage":"exactGrantedSiblingPair","observation":observation,
        "completeRepositoryEvidence":false,"semanticResolution":false,"transitiveTraversal":false,
        "affectedTestsBasis":test_basis,"sourceReturned":false,
        "next":next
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
    fn terminated_default_import_is_impact_only_and_keeps_exact_held_paths() {
        let header = b"import\tlocal\tfrom\t'./lib.js';";
        assert!(default_import_match(header, "lib.js"));
        assert!(!default_import_match(header, "other.js"));
        assert!(named_literal(header, "lib.js").is_none());
        assert!(!literal_match(header, "lib.js"));
        assert!(!reexport_match(header, "lib.js"));
        for invalid in [
            b"import local from './lib.js'".as_slice(),
            b"import local, { other } from './lib.js';",
            b"import * as local from './lib.js';",
            b"import local from './lib.js' with { type: 'json' };",
            b"import return from './lib.js';",
            b"import local from './lib';",
        ] {
            assert!(!default_import_match(invalid, "lib.js"));
        }
        let paths = BTreeSet::from(["src/lib.js".into(), "src/view.test.js".into()]);
        let req = json!({"workspace":"w","action":ACTION,"paths":["src/lib.js"],"maxDepth":1});
        let mut seed_reads = 0;
        let mut prefix_reads = 0;
        let reply = call(
            req.as_object().unwrap(),
            "w",
            &paths,
            |p| {
                assert_eq!(p, "src/lib.js");
                seed_reads += 1;
                true
            },
            |p| {
                assert_eq!(p, "src/view.test.js");
                prefix_reads += 1;
                Some(header.to_vec())
            },
        )
        .unwrap();
        assert_eq!((seed_reads, prefix_reads), (1, 1));
        let data = &reply["structuredContent"];
        assert_eq!(data["observation"], "firstLineLiteralDefaultImport");
        assert_eq!(data["sourceReturned"], false);
        assert_eq!(
            data["importEdges"],
            json!([{"from":"src/view.test.js","to":"src/lib.js"}])
        );
    }

    #[test]
    fn terminated_namespace_import_is_impact_only_and_keeps_exact_held_paths() {
        let header = b"import\t*\tas\tlocal\tfrom\t'./lib.js';";
        assert!(namespace_import_match(header, "lib.js"));
        assert!(!namespace_import_match(header, "other.js"));
        assert!(named_literal(header, "lib.js").is_none());
        assert!(!literal_match(header, "lib.js"));
        assert!(!default_import_match(header, "lib.js"));
        assert!(!reexport_match(header, "lib.js"));
        for invalid in [
            b"import * as local from './lib.js'".as_slice(),
            b"import named, * as local from './lib.js';",
            b"import * as local, { member } from './lib.js';",
            b"import * from './lib.js';",
            b"import * as return from './lib.js';",
            b"import * as local from './lib';",
            b"import * as local from './lib.js' with { type: 'json' };",
        ] {
            assert!(!namespace_import_match(invalid, "lib.js"));
        }
        let paths = BTreeSet::from(["src/lib.js".into(), "src/view.test.js".into()]);
        let req = json!({"workspace":"w","action":ACTION,"paths":["src/lib.js"],"maxDepth":1});
        let mut seed_reads = 0;
        let mut prefix_reads = 0;
        let reply = call(
            req.as_object().unwrap(),
            "w",
            &paths,
            |p| {
                assert_eq!(p, "src/lib.js");
                seed_reads += 1;
                true
            },
            |p| {
                assert_eq!(p, "src/view.test.js");
                prefix_reads += 1;
                Some(header.to_vec())
            },
        )
        .unwrap();
        assert_eq!((seed_reads, prefix_reads), (1, 1));
        let data = &reply["structuredContent"];
        assert_eq!(data["observation"], "firstLineLiteralNamespaceImport");
        assert_eq!(data["sourceReturned"], false);
        assert_eq!(
            data["importEdges"],
            json!([{"from":"src/view.test.js","to":"src/lib.js"}])
        );
    }

    #[test]
    fn terminated_side_effect_import_is_only_an_exact_impact_edge() {
        let header = b"import\t'./lib.js';";
        assert!(side_effect_import_match(header, "lib.js"));
        assert!(!side_effect_import_match(header, "other.js"));
        assert!(named_literal(header, "lib.js").is_none());
        assert!(!literal_match(header, "lib.js"));
        assert!(!default_import_match(header, "lib.js"));
        assert!(!namespace_import_match(header, "lib.js"));
        assert!(!reexport_match(header, "lib.js"));
        for invalid in [
            b"import './lib.js'".as_slice(),
            b"import './lib.js' with { type: 'json' };",
            b"import './lib.js'; import './other.js';",
            b"import('./lib.js');",
            b"import './lib';",
            b"import 'lib.js';",
        ] {
            assert!(!side_effect_import_match(invalid, "lib.js"));
        }
        let paths = BTreeSet::from(["src/lib.js".into(), "src/view.test.js".into()]);
        let req = json!({"workspace":"w","action":ACTION,"paths":["src/lib.js"],"maxDepth":1});
        let mut seed_reads = 0;
        let mut prefix_reads = 0;
        let reply = call(
            req.as_object().unwrap(),
            "w",
            &paths,
            |p| {
                assert_eq!(p, "src/lib.js");
                seed_reads += 1;
                true
            },
            |p| {
                assert_eq!(p, "src/view.test.js");
                prefix_reads += 1;
                Some(header.to_vec())
            },
        )
        .unwrap();
        assert_eq!((seed_reads, prefix_reads), (1, 1));
        let data = &reply["structuredContent"];
        assert_eq!(data["observation"], "firstLineLiteralSideEffectImport");
        assert_eq!(data["sourceReturned"], false);
        assert_eq!(
            data["importEdges"],
            json!([{"from":"src/view.test.js","to":"src/lib.js"}])
        );
    }

    #[test]
    fn explicit_reexport_is_impact_only_and_uses_the_same_exact_holds() {
        let header = b"export { item  as\tother } from './lib.js';";
        assert!(reexport_match(header, "lib.js"));
        assert!(reexport_match(
            b"export { item } from './lib.js';",
            "lib.js"
        ));
        assert!(!reexport_match(header, "other.js"));
        assert!(!literal_match(header, "lib.js"));
        assert!(named_literal(header, "lib.js").is_none());
        for invalid in [
            b"export * from './lib.js';".as_slice(),
            b"export { item as other, second } from './lib.js';",
            b"export { item as other };",
            b"export { item as other } from './lib';",
        ] {
            assert!(!reexport_match(invalid, "lib.js"));
        }
        let paths = BTreeSet::from(["src/lib.js".into(), "src/view.test.js".into()]);
        let req = json!({"workspace":"w","action":ACTION,"paths":["src/lib.js"],"maxDepth":1});
        let mut seed_reads = 0;
        let mut prefix_reads = 0;
        let reply = call(
            req.as_object().unwrap(),
            "w",
            &paths,
            |p| {
                assert_eq!(p, "src/lib.js");
                seed_reads += 1;
                true
            },
            |p| {
                assert_eq!(p, "src/view.test.js");
                prefix_reads += 1;
                Some(header.to_vec())
            },
        )
        .unwrap();
        assert_eq!((seed_reads, prefix_reads), (1, 1));
        let data = &reply["structuredContent"];
        assert_eq!(data["observation"], "firstLineLiteralNamedReexport");
        assert_eq!(data["affectedTestsBasis"], "reexporterFilenameOnly");
        assert_eq!(data["sourceReturned"], false);
        assert_eq!(
            data["importEdges"],
            json!([{"from":"src/view.test.js","to":"src/lib.js"}])
        );
    }

    #[test]
    fn star_reexport_is_a_file_edge_only() {
        for row in [
            "export * from './seed.js';",
            "  export\t*\tas\tColors from \"./seed.js\" ;",
        ] {
            assert!(star_reexport_match(row.as_bytes(), "seed.js"));
            assert!(!reexport_match(row.as_bytes(), "seed.js"));
            assert!(!star_reexport_match(row.as_bytes(), "other.js"));
        }
        for invalid in [
            "export * from './seed.js'",
            "export * as return from './seed.js';",
            "export * as colors as more from './seed.js';",
            "export * from '../seed.js';",
            "export * from './seed.js' with {};",
            "export * from './seed.js'; // note",
            "export * from './seed.js'; export { local };",
            "export { * } from './seed.js';",
        ] {
            assert!(
                !star_reexport_match(invalid.as_bytes(), "seed.js"),
                "{invalid}"
            );
        }
    }

    #[test]
    fn typescript_pair_is_plain_exact_only() {
        let paths = |a: &str, b: &str| BTreeSet::from([a.into(), b.into()]);
        let pair = paths("src/palette.ts", "src/renderer.test.ts");
        assert!(advertises_typescript(&pair));
        assert!(!advertises(&pair));
        for choice in [
            "src/palette.d.ts",
            "src/palette.D.ts",
            "other/palette.ts",
            "src/palette.js",
            "src/palette.tsx",
            "src/secret-token.ts",
        ] {
            assert!(!advertises_typescript(&paths(
                choice,
                "src/renderer.test.ts"
            )));
        }
        assert!(typescript_named_import_match(
            b"import { pigment as local } from './palette.ts';",
            "palette.ts"
        ));
        for header in [
            "import type { Pigment } from './palette.ts';",
            "import { type Pigment } from './palette.ts';",
            "import { type as local } from './palette.ts';",
            "import { Pigment } from './palette';",
            "import { pigment } from './palette.js';",
            "import paint from './palette.ts';",
            "export * from './palette.ts';",
            "import { pigment } from './palette.ts'",
        ] {
            assert!(
                !typescript_named_import_match(header.as_bytes(), "palette.ts"),
                "{header}"
            );
        }
    }

    #[test]
    fn typescript_named_reexport_requires_one_non_type_binding_and_exact_literal_sibling() {
        for header in [
            "export { pigment } from './palette.ts';",
            "  export\t{ pigment as color } from \"./palette.ts\" ;",
        ] {
            assert!(typescript_named_clause(header.as_bytes(), "palette.ts", "export"));
            assert!(!typescript_named_clause(header.as_bytes(), "other.ts", "export"));
        }
        for header in [
            "export type { Pigment } from './palette.ts';",
            "export { type Pigment } from './palette.ts';",
            "export { type as Color } from './palette.ts';",
            "export { pigment, shade } from './palette.ts';",
            "export { pigment } from './palette.ts'",
            "export { pigment } from '../palette.ts';",
            "export { pigment } from './palette.ts' with {};",
            "export { pigment } from './palette.ts'; local();",
        ] {
            assert!(
                !typescript_named_clause(header.as_bytes(), "palette.ts", "export"),
                "{header}"
            );
        }
    }

    #[test]
    fn typescript_default_and_namespace_report_only_complete_static_file_edges() {
        for (line, observation) in [
            (
                "import local from './palette.ts';",
                "firstLineLiteralTypeScriptDefaultImport",
            ),
            (
                "  import\t*\tas\tColors from \"./palette.ts\" ;",
                "firstLineLiteralTypeScriptNamespaceImport",
            ),
            (
                "import { pigment as local } from './palette.ts';",
                "firstLineLiteralTypeScriptNamedImport",
            ),
        ] {
            assert_eq!(
                typescript_import_observation(line.as_bytes(), "palette.ts"),
                Some(observation)
            );
            assert_eq!(
                typescript_import_observation(line.as_bytes(), "other.ts"),
                None
            );
        }
        for invalid in [
            "import type from './palette.ts';",
            "import type Color from './palette.ts';",
            "import type * as Colors from './palette.ts';",
            "import Color, { type Pigment } from './palette.ts';",
            "import Color, * as Color from './palette.ts';",
            "import Color = require('./palette.ts');",
            "import * as Colors from './palette.ts'",
            "import * as Colors from '../palette.ts';",
            "import Color from './palette.js';",
            "import * as Colors from './palette.ts' with {};",
            "import './palette.ts'",
            "export * from './palette.ts';",
        ] {
            assert_eq!(
                typescript_import_observation(invalid.as_bytes(), "palette.ts"),
                None,
                "{invalid}"
            );
        }
    }

    #[test]
    fn typescript_grouped_named_import_requires_two_to_four_distinct_value_bindings() {
        for header in [
            "import { pigment, shade } from './palette.ts';",
            "import { pigment as hue, shade, tint as tone, level, } from './palette.ts';",
        ] {
            assert!(typescript_grouped_named_clause(header.as_bytes(), "palette.ts", "import"));
            assert!(!typescript_grouped_named_clause(header.as_bytes(), "other.ts", "import"));
        }
        for header in [
            "import { pigment, } from './palette.ts';",
            "import { pigment, type Shade } from './palette.ts';",
            "import { pigment, type as shade } from './palette.ts';",
            "import type { Pigment, Shade } from './palette.ts';",
            "import { pigment, pigment as shade } from './palette.ts';",
            "import { pigment as shade, tint as shade } from './palette.ts';",
            "import { pigment,, shade } from './palette.ts';",
            "import { pigment, shade, tint, level, width } from './palette.ts';",
            "import { pigment, shade } from './palette.ts'",
            "export { pigment, shade } from './palette.ts';",
        ] {
            assert!(!typescript_grouped_named_clause(header.as_bytes(), "palette.ts", "import"), "{header}");
        }
    }

    #[test]
    fn typescript_grouped_named_reexport_reuses_exact_value_list_boundaries() {
        for header in [
            "export { pigment, shade } from './palette.ts';",
            "export { pigment as tone, shade as outline, level, tint, } from './palette.ts';",
        ] {
            assert!(typescript_grouped_named_clause(header.as_bytes(), "palette.ts", "export"));
            assert!(!typescript_grouped_named_clause(header.as_bytes(), "other.ts", "export"));
        }
        for header in [
            "export type { Pigment, Shade } from './palette.ts';",
            "export { pigment, type Shade } from './palette.ts';",
            "export { pigment as shadow, shade as shadow } from './palette.ts';",
            "export { pigment, shade } from '../palette.ts';",
        ] {
            assert!(!typescript_grouped_named_clause(header.as_bytes(), "palette.ts", "export"), "{header}");
        }
    }

    #[test]
    fn typescript_mixed_default_and_named_import_shares_one_four_binding_budget() {
        for header in [
            "import Color, { pigment } from './palette.ts';",
            "import pigment, { color } from './palette.ts';",
            "import palette, { pigment as hue, shade, tint, } from './palette.ts';",
        ] {
            assert!(typescript_default_and_named_import(header.as_bytes(), "palette.ts"));
            assert!(!typescript_default_and_named_import(header.as_bytes(), "other.ts"));
        }
        for header in [
            "import type palette, { pigment } from './palette.ts';",
            "import palette, { type Pigment } from './palette.ts';",
            "import palette, { pigment as palette } from './palette.ts';",
            "import palette, { pigment, shade, tint, level } from './palette.ts';",
            "import palette, * as shade from './palette.ts';",
            "import palette, { pigment } from './palette.ts'",
        ] {
            assert!(!typescript_default_and_named_import(header.as_bytes(), "palette.ts"), "{header}");
        }
    }

    #[test]
    fn typescript_mixed_default_namespace_requires_two_distinct_values() {
        for header in [
            "import Color, * as Colors from './palette.ts';",
            "import pigment, * as colors from './palette.ts';",
            "  import\tpalette , *\tas colors from \"./palette.ts\" ;",
        ] {
            assert!(typescript_default_and_namespace_import(header.as_bytes(), "palette.ts"));
            assert!(!typescript_default_and_namespace_import(header.as_bytes(), "other.ts"));
        }
        for header in [
            "import type palette, * as colors from './palette.ts';",
            "import palette, * as palette from './palette.ts';",
            "import palette, * as colors from './palette.ts'",
            "import palette, * as colors from '../palette.ts';",
            "import palette, * as colors from './palette.ts' with {};",
            "import palette, * as colors, tint from './palette.ts';",
        ] {
            assert!(!typescript_default_and_namespace_import(header.as_bytes(), "palette.ts"), "{header}");
        }
    }

    #[test]
    fn typescript_multiline_import_reports_one_bounded_exact_value_edge() {
        for text in [
            "import {\n  pigment\n} from './palette.ts';",
            "import {\r\n  pigment as hue,\r\n  tint,\r\n} from './palette.ts';\r\n",
        ] {
            assert!(typescript_multiline_named_import(text.as_bytes(), "palette.ts"));
            assert!(!typescript_multiline_named_import(text.as_bytes(), "other.ts"));
        }
        for text in [
            "import { pigment,\n  tint } from './palette.ts';",
            "import {\n  pigment, tint\n} from './palette.ts';",
            "import {\n  pigment\n  tint\n} from './palette.ts';",
            "import {\n  type Pigment\n} from './palette.ts';",
            "import {\n  pigment as hue,\n  tint as hue\n} from './palette.ts';",
            "import {\n  pigment\n} from './palette.ts'",
            "import {\n  pigment\n} from '../palette.ts';",
        ] {
            assert!(!typescript_multiline_named_import(text.as_bytes(), "palette.ts"), "{text}");
        }
    }

    #[test]
    fn typescript_side_effect_import_admits_only_a_terminated_exact_sibling() {
        for line in ["import './palette.ts';", "  import\t\"./palette.ts\" ;"] {
            assert_eq!(
                typescript_import_observation(line.as_bytes(), "palette.ts"),
                Some("firstLineLiteralTypeScriptSideEffectImport")
            );
        }
        for line in [
            "import './palette.ts'",
            "import './palette.ts'; import './other.ts';",
            "import './palette.ts' with {};",
            "import './palette.js';",
            "import '../palette.ts';",
            "import('./palette.ts');",
            "import 'palette.ts';",
            "export * from './palette.ts';",
        ] {
            assert_eq!(
                typescript_import_observation(line.as_bytes(), "palette.ts"),
                None,
                "{line}"
            );
        }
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
