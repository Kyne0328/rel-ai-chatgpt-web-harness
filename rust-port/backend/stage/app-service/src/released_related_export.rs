//! Positive named export/import navigation for two already-granted JS or TS
//! siblings. This is first-line syntactic evidence, not graph or resolution.
use crate::released_import_impact as pair;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

pub(crate) const NAME: &str = "relai_inspect";
pub(crate) const ACTION: &str = "related";
const ASYNC_EXPORT_PREFIX: &str = "export async function ";
const TS_REFUSED: &str = "Related TypeScript export unavailable. Use one simple exact name with a supported bounded typed declaration and matching named import in the two granted sibling .ts files.";
const REFUSED: &str = "Related export unavailable. One simple exact symbol and a matching explicit export/import in the two granted JavaScript files are required.";

pub(crate) fn tool(base: Value) -> Value {
    related_tool(
        base,
        "related: find an exact named export function header (synchronous or async) and its literal named import (including a single as alias) in the two pregranted sibling JS files. A single exported scalar const, or a named function with a bounded multiline header or import, or a first-line named function with a grouped named import of two to four distinct unaliased names, returns locations only without initializer, signature, or import text. A plain named default function (including async, camelCase and PascalCase, optionally after a single leading use client directive) and a first-line same-name default import return locations only. A first-line named function and its exact named import after a contiguous bounded static import prelude return locations only. No repository ranking, graph, body excerpts, or binding resolution.",
    )
}

pub(crate) fn typescript_tool(base: Value) -> Value {
    related_tool(
        base,
        "related: locate a plain exported function with explicit primitive TypeScript types in a first-line or bounded multiline header (async functions require a literal Promise of a primitive or void return annotation), a first-line const arrow function with the same explicit primitive types, an explicitly typed integer or boolean const, or a bounded plain enum, and its matching named import from the exact sibling .ts file, either on the first line or in one bounded multiline statement with at most four one-per-line value names. A first-line named default function with the same explicit types and an exact same-name default import is also supported. For named value declarations, a first-line namespace import followed by one direct member reference in a const initializer reports the member reference location only. A first-line exported primitive type alias or a bounded plain interface with primitive fields also supports an exact first-line named type-only import, including an explicitly type-only name in a list of up to four type or value bindings. A first-line explicitly typed function with a lower-camel-case name also supports its exact named value import. A first-line plain exported class and its exact named value import are also supported. Conventional capitalized names are supported for classes and interfaces. For a first-line named function, its exact named import may also follow a contiguous bounded static import prelude. Returns only the two file and line locations, without signatures, snippets, module resolution, or execution.",
    )
}

fn related_tool(mut base: Value, description: &str) -> Value {
    let old = base["inputSchema"].clone();
    let mut fields = old["properties"].clone();
    if let Some(actions) = fields["action"]["enum"].as_array_mut() {
        actions.push(json!(ACTION));
    }
    let symbol_pattern = "^[A-Za-z][A-Za-z0-9]*$";
    fields["symbol"] =
        json!({"type":"string","minLength":3,"maxLength":64,"pattern":symbol_pattern});
    let related_schema = json!({
        "type":"object","additionalProperties":false,"required":["workspace","action","symbol"],
        "properties":{"workspace":fields["workspace"],
            "action":{"type":"string","const":ACTION},"symbol":fields["symbol"],
            "maxResults":{"type":"number","minimum":2,"maximum":1000}}
    });
    let text = base["description"].as_str().unwrap_or_default();
    base["description"] = json!(format!("{text} {description}"));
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

// Lower-camel-case exported functions use the same exact, bounded typed
// header and named value import checks. This does not admit indirect names.
fn typescript_camel_function_import_line(
    declaration: &[u8], importer: &[u8], target_leaf: &str, symbol: &str,
) -> Option<u32> {
    if !alphanumeric_related_query(symbol)
        || !symbol.as_bytes()[0].is_ascii_lowercase()
        || !symbol.bytes().any(|b| b.is_ascii_uppercase())
        || typescript_function_header(declaration, symbol).is_none()
    {
        return None;
    }
    typescript_named_value_import_line(importer, target_leaf, symbol)
}

fn alphanumeric_related_query(name: &str) -> bool {
    (3..=64).contains(&name.len())
        && pair::identifier(name)
        && name.as_bytes()[0].is_ascii_alphabetic()
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric())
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

fn typescript_function_header(bytes: &[u8], name: &str) -> Option<()> {
    fn trim(s: &str) -> &str {
        s.trim_matches([' ', '\t'])
    }
    fn primitive(s: &str) -> bool {
        matches!(
            trim(s),
            "number" | "string" | "boolean" | "bigint" | "symbol"
        )
    }
    let line = trimmed(bytes)?;
    let (rest, is_async) = if let Some(rest) = line.strip_prefix(ASYNC_EXPORT_PREFIX) {
        (rest, true)
    } else {
        (line.strip_prefix("export function ")?, false)
    };
    let body = rest.strip_prefix(name)?.strip_prefix('(')?;
    let (params, return_annotation) = body.split_once(')')?;
    let return_type = trim(
        trim(return_annotation)
            .strip_prefix(':')?
            .strip_suffix('{')?,
    );
    // This is the exact lexical spelling of one annotation, not a resolved
    // Promise type. Parameters and the opening brace keep their prior bounds.
    let return_type = if is_async {
        trim(return_type.strip_prefix("Promise<")?.strip_suffix('>')?)
    } else {
        return_type
    };
    if return_type != "void" && !primitive(return_type) {
        return None;
    }
    if !trim(params).is_empty() {
        let mut seen = BTreeSet::new();
        for param in params.split(',') {
            let (param_name, kind) = param.split_once(':')?;
            let param_name = trim(param_name);
            if seen.len() == 4
                || !pair::identifier(param_name)
                || !seen.insert(param_name)
                || !primitive(kind)
            {
                return None;
            }
        }
    }
    Some(())
}

fn typescript_scalar_const_header(bytes: &[u8], name: &str) -> bool {
    let Some((kind, literal)) = trimmed(bytes)
        .and_then(|line| line.strip_prefix("export const "))
        .and_then(|tail| tail.strip_prefix(name))
        .and_then(|tail| tail.trim_start_matches([' ', '\t']).strip_prefix(':'))
        .and_then(|tail| tail.strip_suffix(';'))
        .and_then(|tail| tail.split_once('='))
    else {
        return false;
    };
    // Only classify a complete primitive literal. Never expose, interpret,
    // or resolve a value or use it to derive a path or other relationship.
    let literal = literal.trim_matches([' ', '\t']);
    match kind.trim_matches([' ', '\t']) {
        "boolean" => matches!(literal, "true" | "false"),
        "number" => {
            let digits = literal.strip_prefix('-').unwrap_or(literal);
            (1..=16).contains(&digits.len())
                && (!digits.starts_with('0') || digits.len() == 1)
                && digits.bytes().all(|byte| byte.is_ascii_digit())
        }
        _ => false,
    }
}

fn javascript_scalar_const_header(bytes: &[u8], name: &str) -> bool {
    let Some(value) = trimmed(bytes)
        .and_then(|line| line.strip_prefix("export const "))
        .and_then(|tail| tail.strip_prefix(name))
        .and_then(|tail| tail.trim_start_matches([' ', '\t']).strip_prefix('='))
        .and_then(|tail| tail.strip_suffix(';'))
    else {
        return false;
    };
    let value = value.trim_matches([' ', '\t']);
    let digits = value.strip_prefix('-').unwrap_or(value);
    if matches!(value, "true" | "false" | "null")
        || ((1..=16).contains(&digits.len())
            && (!digits.starts_with('0') || digits.len() == 1)
            && digits.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return true;
    }
    // This is a narrow lexical test only: no escaping, evaluation, or copying.
    let Some(quote) = value.chars().next().filter(|q| matches!(q, '\'' | '"')) else {
        return false;
    };
    value.strip_prefix(quote).and_then(|v| v.strip_suffix(quote)).is_some_and(|v| {
        v.len() <= 128 && v.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b' ' | b'_' | b'-'))
    })
}

fn typescript_arrow_header(bytes: &[u8], name: &str) -> bool {
    let Some(rest) = trimmed(bytes)
        .and_then(|line| line.strip_prefix("export const "))
        .and_then(|line| line.strip_prefix(name))
        .and_then(|tail| tail.trim_start_matches([' ', '\t']).strip_prefix('='))
        .map(|tail| tail.trim_matches([' ', '\t']))
    else {
        return false;
    };
    let (rest, function) = if let Some(tail) = rest.strip_prefix("async") {
        if !tail.starts_with([' ', '\t']) {
            return false;
        }
        (tail.trim_start_matches([' ', '\t']), ASYNC_EXPORT_PREFIX)
    } else {
        (rest, "export function ")
    };
    let Some(signature) = rest.strip_suffix('{')
        .map(|tail| tail.trim_end_matches([' ', '\t']))
        .and_then(|tail| tail.strip_suffix("=>"))
        .map(|tail| tail.trim_end_matches([' ', '\t']))
    else {
        return false;
    };
    if !signature.starts_with('(') {
        return false;
    }
    // Validate only the equivalent bounded signature. Never inspect the
    // body or execute/resolve the arrow, type annotation, or return value.
    let header = format!("{function}{name}{signature} {{");
    typescript_function_header(header.as_bytes(), name).is_some()
}

fn typescript_declaration_header(bytes: &[u8], name: &str) -> bool {
    typescript_function_header(bytes, name).is_some()
        || typescript_arrow_header(bytes, name)
        || typescript_scalar_const_header(bytes, name)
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

// Match only an original name explicitly present in one bounded first-line
// group. Other names and the import text are not included in the response.
fn javascript_grouped_import(line: &str, target_leaf: &str, symbol: &str) -> bool {
    let Some((clause, tail)) = line
        .strip_prefix("import")
        .filter(|after| after.starts_with([' ', '\t']))
        .and_then(|after| after.trim_start_matches([' ', '\t']).strip_prefix('{'))
        .and_then(|after| after.split_once('}'))
    else {
        return false;
    };
    let mut names = BTreeSet::new();
    for name in clause.split(',').map(|s| s.trim_matches([' ', '\t'])) {
        if names.len() == 4 || !pair::identifier(name) || !names.insert(name) {
            return false;
        }
    }
    if names.len() < 2 || !names.contains(symbol) {
        return false;
    }
    let original = format!("import {{ {symbol} }}{tail}");
    pair::named_literal(original.as_bytes(), target_leaf) == Some(symbol)
}

// Recognize only complete ordinary one-line import statements as lexical
// prelude. Their targets are never opened, returned, or used to resolve names.
fn simple_import_prelude(line: &str) -> Option<Option<&str>> {
    fn horizontal(s: &str) -> &str { s.trim_matches([' ', '\t']) }
    let statement = line.strip_prefix("import")?;
    if !statement.starts_with([' ', '\t']) {
        return None;
    }
    let statement = horizontal(horizontal(statement).strip_suffix(';')?);
    let quote_start = statement.find(['\'', '"'])?;
    let (head, tail) = statement.split_at(quote_start);
    let quote = tail.chars().next()?;
    let specifier = tail.strip_prefix(quote)?.strip_suffix(quote)?.strip_prefix("./")?;
    let stem = specifier.strip_suffix(".js").or_else(|| specifier.strip_suffix(".ts"))?;
    if stem.len() > 64 || !stem.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        || !stem.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return None;
    }
    if head.is_empty() {
        return Some(None);
    }
    let left = horizontal(head).strip_suffix("from")?;
    if !left.ends_with([' ', '\t']) {
        return None;
    }
    let binding = horizontal(left);
    let binding = if let Some(after) = binding.strip_prefix('{') {
        horizontal(after.strip_suffix('}')?)
    } else {
        binding
    };
    pair::identifier(binding).then_some(Some(binding))
}

fn named_import_after_prelude(prefix: &[u8], target_leaf: &str, symbol: &str) -> Option<u32> {
    if prefix.len() > pair::PREFIX_CAP {
        return None;
    }
    let mut saw_import = false;
    let mut bindings = BTreeSet::new();
    for (index, raw) in prefix.split(|&b| b == b'\n').take(5).enumerate() {
        let line = trimmed(raw.strip_suffix(b"\r").unwrap_or(raw))?;
        if line.is_empty() {
            continue;
        }
        if pair::named_literal(line.as_bytes(), target_leaf) == Some(symbol) {
            return saw_import.then_some(index as u32 + 1);
        }
        if let Some(binding) = simple_import_prelude(line)? {
            // Do not describe a relation in the presence of a duplicate
            // local binding in the observed prelude.
            if binding == symbol || !bindings.insert(binding) {
                return None;
            }
        }
        saw_import = true;
    }
    None
}

fn typescript_function_import_after_prelude(
    declaration: &[u8], importer: &[u8], target_leaf: &str, symbol: &str,
) -> Option<u32> {
    if !symbol.as_bytes()[0].is_ascii_lowercase() {
        return None;
    }
    typescript_function_header(declaration, symbol)?;
    named_import_after_prelude(importer, target_leaf, symbol)
}

fn first_prefix_line(prefix: &[u8]) -> &[u8] {
    if let Some(index) = prefix.iter().position(|byte| *byte == b'\n') {
        let line = &prefix[..index];
        line.strip_suffix(b"\r").unwrap_or(line)
    } else {
        prefix
    }
}

fn multiline_function_export(prefix: &[u8], symbol: &str) -> bool {
    if prefix.len() > pair::PREFIX_CAP {
        return false;
    }
    let mut lines = prefix.split(|byte| *byte == b'\n');
    let Some(first) = lines.next().and_then(|line| trimmed(line.strip_suffix(b"\r").unwrap_or(line))) else {
        return false;
    };
    let rest = if let Some(value) = first.strip_prefix("export function ") {
        value
    } else if let Some(value) = first.strip_prefix(ASYNC_EXPORT_PREFIX) {
        value
    } else {
        return false;
    };
    if rest.strip_suffix('(') != Some(symbol) {
        return false;
    }
    let mut seen = BTreeSet::new();
    let mut needs_parameter = false;
    for line in lines.take(5) {
        let Some(line) = trimmed(line.strip_suffix(b"\r").unwrap_or(line)) else {
            return false;
        };
        if line == ") {" {
            return !needs_parameter;
        }
        if seen.len() == 4 || (!seen.is_empty() && !needs_parameter) {
            return false;
        }
        let name = line.strip_suffix(',').unwrap_or(line).trim_end_matches([' ', '\t']);
        if !pair::identifier(name) || !seen.insert(name) {
            return false;
        }
        needs_parameter = line.ends_with(',');
    }
    false
}

fn multiline_named_import(prefix: &[u8], target_leaf: &str, symbol: &str) -> bool {
    if prefix.len() > pair::PREFIX_CAP {
        return false;
    }
    let mut lines = prefix.split(|byte| *byte == b'\n');
    let mut next = || {
        let line = lines.next()?;
        // Only these three bounded lines enter the matcher; no body is parsed.
        trimmed(line.strip_suffix(b"\r").unwrap_or(line))
    };
    let (Some(open), Some(binding), Some(close)) = (next(), next(), next()) else {
        return false;
    };
    // A deliberately closed three-line shape. Existing named/alias and
    // literal-sibling validation provides the remaining syntax checks.
    if !matches!(open, "import {" | "import\t{")
        || binding.is_empty()
        || !binding.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b' ' | b'\t'))
        || !close.starts_with('}')
    {
        return false;
    }
    matches_named_import(&format!("import {{ {binding} {close}"), target_leaf, symbol)
}

fn typescript_multiline_export(prefix: &[u8], symbol: &str) -> bool {
    if prefix.len() > pair::PREFIX_CAP {
        return false;
    }
    let mut lines = prefix.split(|byte| *byte == b'\n');
    let Some(first) = lines.next().and_then(|line| trimmed(line.strip_suffix(b"\r").unwrap_or(line))) else {
        return false;
    };
    if first.strip_prefix("export function ")
        .or_else(|| first.strip_prefix(ASYNC_EXPORT_PREFIX))
        .and_then(|tail| tail.strip_suffix('(')) != Some(symbol)
    {
        return false;
    }
    let mut joined = String::from(first);
    let mut parameters = 0;
    let mut need_parameter = false;
    for line in lines.take(5) {
        let Some(line) = trimmed(line.strip_suffix(b"\r").unwrap_or(line)) else {
            return false;
        };
        if line.starts_with(')') {
            if need_parameter {
                return false;
            }
            joined.push_str(line);
            return typescript_function_header(joined.as_bytes(), symbol).is_some();
        }
        // Do not let multiple parameters share a line or an empty/cut line
        // silently reassemble into a valid-looking signature.
        let parameter = line.strip_suffix(',').unwrap_or(line);
        if parameters == 4 || (parameters != 0 && !need_parameter)
            || parameter.is_empty() || parameter.contains([',', '(', ')', '{', '}'])
        {
            return false;
        }
        joined.push_str(line);
        parameters += 1;
        need_parameter = line.ends_with(',');
    }
    false
}

fn typescript_enum_declaration(prefix: &[u8], symbol: &str) -> bool {
    if prefix.len() > pair::PREFIX_CAP {
        return false;
    }
    let Ok(prefix) = std::str::from_utf8(prefix) else { return false; };
    fn trim_horizontal(text: &str) -> &str { text.trim_matches([' ', '\t']) }
    let mut lines = prefix.lines();
    let Some(first) = lines.next()
        .map(|line| line.trim_matches([' ', '\t']))
        .and_then(|line| line.strip_prefix("export enum "))
        .and_then(|line| line.strip_prefix(symbol))
        .and_then(|tail| tail.trim_start_matches([' ', '\t']).strip_prefix('{'))
    else {
        return false;
    };
    let mut members = String::new();
    // Exact closed span at the top of the granted file. Remaining lines
    // cannot affect or be included in this metadata-only declaration.
    for piece in std::iter::once(first).chain(lines.take(5)) {
        if let Some((body, tail)) = piece.split_once('}') {
            if !matches!(trim_horizontal(tail), "" | ";") {
                return false;
            }
            members.push_str(body);
            let members = trim_horizontal(&members);
            let members = members.strip_suffix(',').unwrap_or(members);
            let mut seen = BTreeSet::new();
            return members.split(',').all(|entry| {
                let entry = trim_horizontal(entry);
                if seen.len() == 4 {
                    return false;
                }
                let label = if let Some((label, value)) = entry.split_once('=') {
                    let value = trim_horizontal(value);
                    let digits = value.strip_prefix('-').unwrap_or(value);
                    if !(1..=16).contains(&digits.len())
                        || (digits.starts_with('0') && digits.len() != 1)
                        || !digits.bytes().all(|byte| byte.is_ascii_digit())
                    {
                        return false;
                    }
                    trim_horizontal(label)
                } else {
                    entry
                };
                pair::identifier(label) && seen.insert(label)
            });
        }
        members.push_str(piece);
        // Preserve newline separation so two words on successive lines
        // cannot be combined into a single valid identifier.
        members.push(' ');
    }
    false
}

fn typescript_default_function_import_line(
    declaration: &[u8],
    importer: &[u8],
    target_leaf: &str,
    symbol: &str,
) -> Option<u32> {
    let signature = trimmed(declaration)?.strip_prefix("export default ")?;
    let proof = format!("export {signature}");
    typescript_function_header(proof.as_bytes(), symbol)?;

    literal_default_import(importer, target_leaf, symbol).map(|()| 1)
}

fn literal_default_import(importer: &[u8], target_leaf: &str, symbol: &str) -> Option<()> {
    let statement = trimmed(importer)?.strip_prefix("import")?;
    if !statement.starts_with([' ', '\t']) {
        return None;
    }
    let tail = statement.trim_start_matches([' ', '\t']).strip_prefix(symbol)?;
    if !tail.starts_with([' ', '\t']) {
        return None;
    }
    // Only the exact default/local name is evidence here; never follow
    // aliases or derive a path, and do not copy any source into the result.
    let named = format!("import {{ {symbol} }}{tail}");
    (pair::named_literal(named.as_bytes(), target_leaf) == Some(symbol)).then_some(())
}

fn javascript_default_function_location(
    declaration: &[u8], importer: &[u8], target_leaf: &str, symbol: &str,
) -> Option<u32> {
    literal_default_import(importer, target_leaf, symbol)?;
    let mut lines = declaration
        .split(|&b| b == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line))
        .enumerate();
    let (mut number, mut line) = lines.next()?;
    // Framework client modules place this directive before any module code.
    // Skip just this exact standalone statement and at most two blank lines.
    // Never scan arbitrary code, strings, comments, or nested declarations.
    if matches!(trimmed(line)?, "'use client';" | "\"use client\";") {
        loop {
            (number, line) = lines.next()?;
            if number > 3 {
                return None;
            }
            if !trimmed(line)?.is_empty() {
                break;
            }
        }
    }
    named_function_header(line, symbol, "export default function ")
        .or_else(|| named_function_header(line, symbol, "export default async function "))?;
    Some(number as u32 + 1)
}

fn typescript_plain_class_header(declaration: &[u8], symbol: &str) -> bool {
    let Some(tail) = trimmed(declaration)
        .and_then(|line| line.strip_prefix("export class "))
        .and_then(|line| line.strip_prefix(symbol))
        .and_then(|rest| rest.trim_start_matches([' ', '\t']).strip_prefix('{'))
    else {
        return false;
    };
    // A simple opening header or a completely empty single-line class is
    // sufficient for lexical location evidence. Never parse class members.
    matches!(tail.trim_matches([' ', '\t']), "" | "}" | "};")
}

fn typescript_class_import_line(
    declaration: &[u8], importer: &[u8], target_leaf: &str, symbol: &str,
) -> Option<u32> {
    if !typescript_plain_class_header(declaration, symbol) {
        return None;
    }
    typescript_named_value_import_line(importer, target_leaf, symbol)
}

fn typescript_primitive_type_alias(bytes: &[u8], symbol: &str) -> bool {
    let Some(types) = trimmed(bytes)
        .and_then(|line| line.strip_prefix("export type "))
        .and_then(|line| line.strip_prefix(symbol))
        .and_then(|rest| rest.trim_start_matches([' ', '\t']).strip_prefix('='))
        .and_then(|rest| rest.strip_suffix(';'))
    else {
        return false;
    };
    let mut seen = BTreeSet::new();
    // The supported right-hand side is a narrow lexical whitelist. It is
    // never reported, resolved, evaluated, or used to derive another path.
    types.split('|').all(|part| {
        let name = part.trim_matches([' ', '\t']);
        seen.len() < 4
            && matches!(name, "number" | "string" | "boolean" | "bigint" | "symbol" | "undefined" | "null")
            && seen.insert(name)
    })
}

fn typescript_primitive_alias_import_line(
    declaration: &[u8],
    importer: &[u8],
    target_leaf: &str,
    symbol: &str,
) -> Option<u32> {
    if !typescript_primitive_type_alias(declaration, symbol) {
        return None;
    }
    typescript_named_type_import(importer, target_leaf, symbol)
}

fn typescript_named_type_import(importer: &[u8], target_leaf: &str, symbol: &str) -> Option<u32> {
    let statement = trimmed(importer)?.strip_prefix("import")?;
    if !statement.starts_with([' ', '\t']) {
        return None;
    }
    let statement = statement.trim_start_matches([' ', '\t']);
    if let Some(named) = statement.strip_prefix("type") {
        if !named.starts_with([' ', '\t']) {
            return None;
        }
        // Reuse the unchanged single named-binding and exact same-sibling
        // literal test. This branch is not available for value declarations.
        let named = format!("import{named}");
        return matches_named_import(&named, target_leaf, symbol).then_some(1);
    }
    let (items, tail) = statement.strip_prefix('{')?.split_once('}')?;
    // Validate the actual source clause, not an inferred or resolved path.
    if pair::named_literal(format!("import {{ {symbol} }}{tail}").as_bytes(), target_leaf) != Some(symbol) {
        return None;
    }
    let items = items.trim_matches([' ', '\t']);
    let items = items.strip_suffix(',').unwrap_or(items);
    let mut originals = BTreeSet::new();
    let mut locals = BTreeSet::new();
    let mut matched = false;
    for item in items.split(',') {
        let mut words = item.split([' ', '\t']).filter(|word| !word.is_empty());
        let first = words.next()?;
        let explicit_type = first == "type";
        let original = if explicit_type { words.next()? } else { first };
        let local = match (words.next(), words.next(), words.next()) {
            (None, None, None) => original,
            (Some("as"), Some(local), None) => local,
            _ => return None,
        };
        if originals.len() == 4
            || original == "type"
            || !pair::identifier(original)
            || !pair::identifier(local)
            || !originals.insert(original)
            || !locals.insert(local)
        {
            return None;
        }
        matched |= explicit_type && original == symbol;
    }
    matched.then_some(1)
}

fn typescript_primitive_interface(prefix: &[u8], symbol: &str) -> bool {
    if prefix.len() > pair::PREFIX_CAP {
        return false;
    }
    let Ok(prefix) = std::str::from_utf8(prefix) else { return false; };
    let mut lines = prefix.lines();
    let Some(open) = lines.next()
        .map(|line| line.trim_matches([' ', '\t']))
        .and_then(|line| line.strip_prefix("export interface "))
        .and_then(|line| line.strip_prefix(symbol))
        .and_then(|rest| rest.trim_start_matches([' ', '\t']).strip_prefix('{'))
    else {
        return false;
    };
    let mut fields = String::new();
    for line in std::iter::once(open).chain(lines.take(5)) {
        if let Some((inside, tail)) = line.split_once('}') {
            if !matches!(tail.trim_matches([' ', '\t']), "" | ";") {
                return false;
            }
            fields.push_str(inside);
            let fields = fields.trim_matches([' ', '\t']);
            let fields = fields.strip_suffix(';').unwrap_or(fields);
            let mut seen = BTreeSet::new();
            return fields.split(';').all(|field| {
                let field = field.trim_matches([' ', '\t']);
                let field = field.strip_prefix("readonly")
                    .filter(|rest| rest.starts_with([' ', '\t']))
                    .map(|rest| rest.trim_start_matches([' ', '\t']))
                    .unwrap_or(field);
                let Some((name, kind)) = field.split_once(':') else { return false; };
                let name = name.trim_matches([' ', '\t']);
                let name = name.strip_suffix('?').unwrap_or(name).trim_end_matches([' ', '\t']);
                let kind = kind.trim_matches([' ', '\t']);
                seen.len() < 4
                    && pair::identifier(name)
                    && seen.insert(name)
                    && matches!(kind, "number" | "string" | "boolean" | "bigint" | "symbol")
            });
        }
        fields.push_str(line);
        fields.push(' ');
    }
    false
}

fn typescript_interface_import_line(
    declaration: &[u8], importer: &[u8], target_leaf: &str, symbol: &str,
) -> Option<u32> {
    if !typescript_primitive_interface(declaration, symbol) {
        return None;
    }
    typescript_named_type_import(importer, target_leaf, symbol)
}

fn typescript_namespace_reference_line(prefix: &[u8], target_leaf: &str, symbol: &str) -> Option<u32> {
    if prefix.len() > pair::PREFIX_CAP {
        return None;
    }
    fn keyword<'a>(line: &'a str, word: &str) -> Option<&'a str> {
        let tail = line.strip_prefix(word)?;
        tail.starts_with([' ', '\t']).then(|| tail.trim_start_matches([' ', '\t']))
    }
    let mut lines = std::str::from_utf8(prefix).ok()?.lines();
    let import = lines.next()?.trim_matches([' ', '\t']);
    let (namespace, tail) = keyword(keyword(keyword(import, "import")?, "*")?, "as")?
        .split_once([' ', '\t'])?;
    if !pair::identifier(namespace) {
        return None;
    }
    let named = format!("import {{ {symbol} }}{tail}");
    if pair::named_literal(named.as_bytes(), target_leaf) != Some(symbol) {
        return None;
    }
    let line = lines.next()?.trim_matches([' ', '\t']);
    let line = if let Some(line) = keyword(line, "export") { line } else { line };
    let (binding, reference) = keyword(line, "const")?.strip_suffix(';')?.split_once('=')?;
    let binding = binding.trim_matches([' ', '\t']);
    if binding == namespace || !pair::identifier(binding) {
        return None;
    }
    // The only admitted expression is the explicit namespace and original
    // member. No call, indirect alias, computed access or evaluation.
    let (owner, member) = reference.trim_matches([' ', '\t']).split_once('.')?;
    (owner == namespace && member == symbol).then_some(2)
}

fn typescript_named_value_import_line(prefix: &[u8], target_leaf: &str, symbol: &str) -> Option<u32> {
    if trimmed(first_prefix_line(prefix)).is_some_and(|line| matches_named_import(line, target_leaf, symbol)) {
        Some(1)
    } else if multiline_named_import(prefix, target_leaf, symbol) {
        Some(2)
    } else {
        pair::typescript_grouped_import_location(prefix, target_leaf, symbol)
    }
}

fn typescript_import_line(prefix: &[u8], target_leaf: &str, symbol: &str) -> Option<u32> {
    typescript_named_value_import_line(prefix, target_leaf, symbol)
        .or_else(|| typescript_namespace_reference_line(prefix, target_leaf, symbol))
}

pub(crate) fn call(
    args: &Map<String, Value>,
    workspace: &str,
    paths: &BTreeSet<String>,
    mut prefix: impl FnMut(&str) -> Option<Vec<u8>>,
) -> Result<Value, &'static str> {
    let typescript = pair::advertises_typescript(paths);
    let refused = if typescript { TS_REFUSED } else { REFUSED };
    if args
        .keys()
        .any(|k| !matches!(k.as_str(), "workspace" | "action" | "symbol" | "maxResults"))
        || args.get("workspace").and_then(Value::as_str) != Some(workspace)
        || args.get("action").and_then(Value::as_str) != Some(ACTION)
        || args
            .get("maxResults")
            .is_some_and(|v| !v.as_f64().is_some_and(|n| (2.0..=1000.0).contains(&n)))
        || (!typescript && !pair::advertises(paths))
    {
        return Err(refused);
    }
    let symbol = args
        .get("symbol")
        .and_then(Value::as_str)
        .filter(|s| (!typescript || *s != "type") && alphanumeric_related_query(s))
        .ok_or(refused)?;
    let a = paths.first().ok_or(refused)?;
    let b = paths.last().ok_or(refused)?;
    let a_prefix = prefix(a).ok_or(refused)?;
    let b_prefix = prefix(b).ok_or(refused)?;
    let a_header = first_prefix_line(&a_prefix);
    let b_header = first_prefix_line(&b_prefix);
    if typescript {
        let (exporter, imported_by, import_line) = match (
            (query(symbol) && (typescript_declaration_header(a_header, symbol) || typescript_multiline_export(&a_prefix, symbol)
                || typescript_enum_declaration(&a_prefix, symbol)))
                .then(|| typescript_import_line(&b_prefix, pair::names(a).1, symbol)).flatten()
                .or_else(|| query(symbol).then(|| typescript_default_function_import_line(a_header, b_header, pair::names(a).1, symbol)).flatten())
                .or_else(|| query(symbol).then(|| typescript_primitive_alias_import_line(a_header, b_header, pair::names(a).1, symbol)).flatten())
                .or_else(|| typescript_camel_function_import_line(a_header, &b_prefix, pair::names(a).1, symbol))
                .or_else(|| typescript_class_import_line(a_header, &b_prefix, pair::names(a).1, symbol))
                .or_else(|| typescript_interface_import_line(&a_prefix, b_header, pair::names(a).1, symbol))
                .or_else(|| typescript_function_import_after_prelude(a_header, &b_prefix, pair::names(a).1, symbol)),
            (query(symbol) && (typescript_declaration_header(b_header, symbol) || typescript_multiline_export(&b_prefix, symbol)
                || typescript_enum_declaration(&b_prefix, symbol)))
                .then(|| typescript_import_line(&a_prefix, pair::names(b).1, symbol)).flatten()
                .or_else(|| query(symbol).then(|| typescript_default_function_import_line(b_header, a_header, pair::names(b).1, symbol)).flatten())
                .or_else(|| query(symbol).then(|| typescript_primitive_alias_import_line(b_header, a_header, pair::names(b).1, symbol)).flatten())
                .or_else(|| typescript_camel_function_import_line(b_header, &a_prefix, pair::names(b).1, symbol))
                .or_else(|| typescript_class_import_line(b_header, &a_prefix, pair::names(b).1, symbol))
                .or_else(|| typescript_interface_import_line(&b_prefix, a_header, pair::names(b).1, symbol))
                .or_else(|| typescript_function_import_after_prelude(b_header, &a_prefix, pair::names(b).1, symbol)),
        ) {
            (Some(line), None) => (a, b, line),
            (None, Some(line)) => (b, a, line),
            _ => return Err(refused),
        };
        return Ok(json!({
            "isError":false,
            "content":[{"type":"text","text":"Exact named TypeScript export and its importer. Only the two verified file and line locations are returned."}],
            "structuredContent":{
                "ok":true,"workspace":workspace,"action":ACTION,"query":symbol,
                "strategy":"explicit-typescript-named-export-import-locations","coverage":"exactGrantedSiblingPair",
                "files":[
                    {"path":exporter,"language":"typescript","test":pair::test_name(exporter),"line":1,
                        "reasons":[format!("exact-symbol:{symbol}")]},
                    {"path":imported_by,"language":"typescript","test":pair::test_name(imported_by),"line":import_line,
                        "reasons":[format!("direct-named-import:{symbol}")]}
                ],
                "relation":{"symbol":symbol,"exportedFrom":exporter,"importedBy":imported_by,
                    "exportLine":1,"importLine":import_line,"observation":"lexicalTypeScriptLocations"},
                "matchCount":2,"truncated":false,"rankingPerformed":false,
                "semanticResolution":false,"completeRepositoryEvidence":false,
                "sourceReturned":false,"sourceBodyReturned":false,
                "next":"Use the two line locations for direct review. Other files and module resolution were not inspected."
            }
        }));
    }
    let default_pair = match (
        javascript_default_function_location(&a_prefix, b_header, pair::names(a).1, symbol),
        javascript_default_function_location(&b_prefix, a_header, pair::names(b).1, symbol),
    ) {
        (Some(line), None) => Some((a, b, line)),
        (None, Some(line)) => Some((b, a, line)),
        _ => None,
    };
    if let Some((exporter, imported_by, line)) = default_pair {
        return Ok(json!({
            "isError":false,
            "content":[{"type":"text","text":"Exact named default JavaScript function and its default importer. Only the two verified file and line locations are returned."}],
            "structuredContent":{
                "ok":true,"workspace":workspace,"action":ACTION,"query":symbol,
                "strategy":"explicit-javascript-default-function-locations","coverage":"exactGrantedSiblingPair",
                "files":[
                    {"path":exporter,"language":"javascript","test":pair::test_name(exporter),"line":line,
                        "reasons":[format!("exact-symbol:{symbol}")]},
                    {"path":imported_by,"language":"javascript","test":pair::test_name(imported_by),"line":1,
                        "reasons":[format!("direct-default-import:{symbol}")]}
                ],
                "relation":{"symbol":symbol,"exportedFrom":exporter,"importedBy":imported_by,
                    "exportLine":line,"importLine":1,"observation":"lexicalJavaScriptDefaultFunctionLocations"},
                "matchCount":2,"truncated":false,"rankingPerformed":false,
                "semanticResolution":false,"completeRepositoryEvidence":false,
                "sourceReturned":false,"sourceBodyReturned":false,
                "next":"Review the two locations. No signature, source, or module resolution was returned."
            }
        }));
    }
    // Preserve the original query shape for all other JavaScript relations.
    if !query(symbol) {
        return Err(REFUSED);
    }
    let constant_pair = match (
        javascript_scalar_const_header(a_header, symbol)
            && trimmed(b_header)
                .is_some_and(|line| matches_named_import(line, pair::names(a).1, symbol)),
        javascript_scalar_const_header(b_header, symbol)
            && trimmed(a_header)
                .is_some_and(|line| matches_named_import(line, pair::names(b).1, symbol)),
    ) {
        (true, false) => Some((a, b)),
        (false, true) => Some((b, a)),
        _ => None,
    };
    if let Some((exporter, imported_by)) = constant_pair {
        return Ok(json!({
            "isError":false,
            "content":[{"type":"text","text":"Exact named JavaScript constant and its importer. Only the two verified file and line locations are returned."}],
            "structuredContent":{
                "ok":true,"workspace":workspace,"action":ACTION,"query":symbol,
                "strategy":"explicit-javascript-scalar-const-import-locations","coverage":"exactGrantedSiblingPair",
                "files":[
                    {"path":exporter,"language":"javascript","test":pair::test_name(exporter),"line":1,
                        "reasons":[format!("exact-symbol:{symbol}")]},
                    {"path":imported_by,"language":"javascript","test":pair::test_name(imported_by),"line":1,
                        "reasons":[format!("direct-named-import:{symbol}")]}
                ],
                "relation":{"symbol":symbol,"exportedFrom":exporter,"importedBy":imported_by,
                    "exportLine":1,"importLine":1,"observation":"lexicalJavaScriptConstLocations"},
                "matchCount":2,"truncated":false,"rankingPerformed":false,
                "semanticResolution":false,"completeRepositoryEvidence":false,
                "sourceReturned":false,"sourceBodyReturned":false,
                "next":"Use the two line locations for direct review. Initializer and import text were not returned."
            }
        }));
    }
    let multiline_exporter = match (
        multiline_function_export(&a_prefix, symbol),
        multiline_function_export(&b_prefix, symbol),
    ) {
        (true, false) => Some((a,b,b_header,&b_prefix)),
        (false, true) => Some((b,a,a_header,&a_prefix)),
        _ => None,
    };
    if let Some((exporter, imported_by, importer_line, importer_prefix)) = multiline_exporter {
        let leaf = pair::names(exporter).1;
        let line = if trimmed(importer_line).is_some_and(|header| matches_named_import(header, leaf, symbol)) {
            1
        } else if multiline_named_import(importer_prefix, leaf, symbol) {
            2
        } else {
            return Err(REFUSED);
        };
        return Ok(json!({
            "isError":false,
            "content":[{"type":"text","text":"Exact multiline JavaScript function and its named importer. Only the two verified file and line locations are returned."}],
            "structuredContent":{
                "ok":true,"workspace":workspace,"action":ACTION,"query":symbol,
                "strategy":"explicit-javascript-multiline-export-locations","coverage":"exactGrantedSiblingPair",
                "files":[
                    {"path":exporter,"language":"javascript","test":pair::test_name(exporter),"line":1,
                        "reasons":[format!("exact-symbol:{symbol}")]},
                    {"path":imported_by,"language":"javascript","test":pair::test_name(imported_by),"line":line,
                        "reasons":[format!("direct-named-import:{symbol}")]}
                ],
                "relation":{"symbol":symbol,"exportedFrom":exporter,"importedBy":imported_by,
                    "exportLine":1,"importLine":line,"observation":"lexicalJavaScriptMultilineExportLocations"},
                "matchCount":2,"truncated":false,"rankingPerformed":false,
                "semanticResolution":false,"completeRepositoryEvidence":false,
                "sourceReturned":false,"sourceBodyReturned":false,
                "next":"Review the two verified locations. No source text or module resolution was returned."
            }
        }));
    }
    // Both opens are from the immutable grant; neither request nor source
    // constructs an alternative filesystem path.
    let (exporter, imported_by, export, import_bytes) =
        if let Some(export) = related_export_header(a_header, symbol) {
            (a, b, export, b_header)
        } else if let Some(export) = related_export_header(b_header, symbol) {
            (b, a, export, a_header)
        } else {
            return Err(REFUSED);
        };
    let import = trimmed(import_bytes).ok_or(REFUSED)?;
    if !matches_named_import(import, pair::names(exporter).1, symbol) {
        let importer_prefix = if imported_by == a { &a_prefix } else { &b_prefix };
        let leaf = pair::names(exporter).1;
        let (line, text, strategy, observation) = if javascript_grouped_import(import, leaf, symbol) {
            (1, "Exact JavaScript function and its grouped named importer. Only the two verified file and line locations are returned.",
                "explicit-javascript-grouped-import-locations", "lexicalJavaScriptGroupedImportLocations")
        } else if multiline_named_import(importer_prefix, leaf, symbol) {
            (2, "Exact JavaScript function and its multiline named importer. Only the two verified file and line locations are returned.",
                "explicit-javascript-multiline-import-locations", "lexicalJavaScriptMultilineImportLocations")
        } else if let Some(line) = named_import_after_prelude(importer_prefix, leaf, symbol) {
            (line, "Exact JavaScript function and its named import after the static import prelude. Only the two verified file and line locations are returned.",
                "explicit-javascript-named-import-prelude-locations", "lexicalJavaScriptImportPreludeLocations")
        } else {
            return Err(REFUSED);
        };
        return Ok(json!({
            "isError":false,
            "content":[{"type":"text","text":text}],
            "structuredContent":{
                "ok":true,"workspace":workspace,"action":ACTION,"query":symbol,
                "strategy":strategy,"coverage":"exactGrantedSiblingPair",
                "files":[
                    {"path":exporter,"language":"javascript","test":pair::test_name(exporter),"line":1,
                        "reasons":[format!("exact-symbol:{symbol}")]},
                    {"path":imported_by,"language":"javascript","test":pair::test_name(imported_by),"line":line,
                        "reasons":[format!("direct-named-import:{symbol}")]}
                ],
                "relation":{"symbol":symbol,"exportedFrom":exporter,"importedBy":imported_by,
                    "exportLine":1,"importLine":line,"observation":observation},
                "matchCount":2,"truncated":false,"rankingPerformed":false,
                "semanticResolution":false,"completeRepositoryEvidence":false,
                "sourceReturned":false,"sourceBodyReturned":false,
                "next":"Review the two line locations. No source text, other files, or module resolution were returned."
            }
        }));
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
    fn named_import_prelude_stops_at_non_import_or_ambiguous_binding() {
        let find = |s| named_import_after_prelude(s, "palette.js", "format");
        assert_eq!(find(b"import './before.js';\r\n\r\nimport {format} from './palette.js';"), Some(3));
        assert_eq!(find(b"import p from './p.js';\nimport {q} from './q.js';\nimport {format} from './palette.js';"), Some(3));
        for denied in [
            b"\nimport {format} from './palette.js';".as_slice(),
            b"import /* unsupported */ p from './before.js';\nimport {format} from './palette.js';",
            b"import format from './before.js';\nimport {format} from './palette.js';",
            b"import p from './before.js';\nimport {p} from './before.js';\nimport {format} from './palette.js';",
            b"import p from './before.js';\nimport {format} from './palette.js'; extra();",
            b"import('./before.js');\nimport {format} from './palette.js';",
            b"import '../before.js';\nimport {format} from './palette.js';",
            b"import './before.js';\n\n\n\n\nimport {format} from './palette.js';",
            b"import './before.js';\nlet value = 'other';\nimport {format} from './palette.js';",
        ] {
            assert_eq!(find(denied), None, "{denied:?}");
        }
    }
    #[test]
    fn exact_js_default_function_and_import_are_locations_only() {
        let importer = b"import PalettePanel from './palette.js';";
        let find = |d| javascript_default_function_location(d, importer, "palette.js", "PalettePanel");
        assert_eq!(find(b"export default function PalettePanel(input) {"), Some(1));
        assert_eq!(find(b"'use client';\r\n\t\r\n\r\nexport default async function PalettePanel() {"), Some(4));
        for denied in [
            b"'not a directive';\nexport default function PalettePanel() {".as_slice(),
            b"'use client';\n\n\n\nexport default function PalettePanel() {",
            b"/*\nexport default function PalettePanel() {",
            b"export default function PalettePanel(a, a) {",
            b"export default function PalettePanel(a = one()) {",
            b"export default function PalettePanel() { one(); }",
            b"export default function palettePanel() {",
            b"export default PalettePanel;",
        ] {
            assert_eq!(find(denied), None, "{denied:?}");
        }
        assert_eq!(javascript_default_function_location(
            b"export default function PalettePanel() {",
            b"import PalettePanel from '../palette.js';", "palette.js", "PalettePanel",
        ), None);
    }
    #[test]
    fn js_grouped_import_matches_only_an_original_in_a_bounded_unique_literal_list() {
        let ok = |s| javascript_grouped_import(s, "palette.js", "format");
        assert!(ok("import { format, teal } from './palette.js';"));
        assert!(ok("import\t{a,b,format,c} from \"./palette.js\";"));
        for denied in [
            "import { format } from './palette.js';",
            "import { teal as format, tan } from './palette.js';",
            "import { format, teal, teal } from './palette.js';",
            "import { a, b, c, d, format } from './palette.js';",
            "import { Format, teal } from './palette.js';",
            "import { format, teal } from '../palette.js';",
            "import { format, teal } from './palette.js'; extra();",
        ] {
            assert!(!ok(denied), "{denied}");
        }
    }
    #[test]
    fn typescript_multiline_export_reuses_strict_primitive_header_policy() {
        for bytes in [
            b"export function pigment(\n  colour: number,\n  tint: string\n): number {".as_slice(),
            b"export async function pigment(\r\n  active: boolean\r\n): Promise<boolean> {\r\n",
        ] {
            assert!(typescript_multiline_export(bytes, "pigment"));
            assert!(!typescript_multiline_export(bytes, "other"));
        }
        for text in [
            "export function pigment(\n  colour: number = 4\n): number {",
            "export function pigment(\n  colour: Color\n): number {",
            "export function pigment(\n  colour: number\n  tint: string\n): number {",
            "export function pigment(\n  colour: number, tint: string\n): number {",
            "export function pigment(\n  colour: number,\n): number {",
            "export function pigment(\n  colour: number\n): number { return 2; }",
            "export async function pigment(\n  colour: number\n): Promise<Color> {",
        ] {
            assert!(!typescript_multiline_export(text.as_bytes(), "pigment"), "{text}");
        }
    }

    #[test]
    fn ts_camel_function_is_exact_static_named_value_only() {
        let name = "formatColor";
        let header = b"export function formatColor(shade: number): string {";
        let other = b"import { formatColor as draw } from './palette.ts';";
        assert_eq!(typescript_camel_function_import_line(header,other,"palette.ts",name),Some(1));
        for bad in ["draw","formatcolor","FormatColor","format_Color"] {
            assert_eq!(typescript_camel_function_import_line(header,other,"palette.ts",bad),None);
        }
        for bad in [
            &b"import { formatColor } from './other.ts';"[..],
            b"import type { formatColor } from './palette.ts';",
            b"import * as Palette from './palette.ts';\nconst local = Palette.formatColor;",
            b"import formatColor from './palette.ts';",
        ] {
            assert_eq!(typescript_camel_function_import_line(header,bad,"palette.ts",name),None);
        }
        for bad in [&b"export const formatColor = 3;"[..], b"export function formatColor<T>(x: T): T {",
                    b"function formatColor(n: number): number {",b"export function formatColor(n) {"] {
            assert_eq!(typescript_camel_function_import_line(bad,other,"palette.ts",name),None);
        }
    }

    #[test]
    fn typescript_plain_class_requires_an_exact_name_and_exact_named_value_import() {
        let header = b"export class Palette {";
        let named = b"import { Palette as Local } from './palette.ts';";
        assert_eq!(typescript_class_import_line(header, named, "palette.ts", "Palette"), Some(1));
        assert_eq!(typescript_class_import_line(b"export class Palette {}", named, "palette.ts", "Palette"), Some(1));
        assert_eq!(typescript_class_import_line(header, named, "palette.ts", "palette"), None);
        assert_eq!(typescript_class_import_line(header, named, "palette.ts", "Local"), None);
        assert_eq!(typescript_class_import_line(header, named, "other.ts", "Palette"), None);
        assert_eq!(typescript_class_import_line(header, b"import type { Palette } from './palette.ts';", "palette.ts", "Palette"), None);
        assert_eq!(typescript_class_import_line(header, b"import * as classes from './palette.ts';\nconst alias = classes.Palette;", "palette.ts", "Palette"), None);
        for text in [
            "export default class Palette {",
            "export class Palette extends Other {",
            "export class Palette implements Other {",
            "export class Palette<T> {",
            "export class Palette { shade = 3; }",
            "export class PaletteOther {",
        ] {
            assert!(!typescript_plain_class_header(text.as_bytes(), "Palette"), "{text}");
        }
    }

    #[test]
    fn typescript_namespace_relation_requires_one_explicit_bound_member_reference() {
        let good = b"import * as Palette from './palette.ts';\nexport const preview = Palette.pigment;";
        assert_eq!(typescript_namespace_reference_line(good, "palette.ts", "pigment"), Some(2));
        assert_eq!(typescript_namespace_reference_line(good, "other.ts", "pigment"), None);
        assert_eq!(typescript_namespace_reference_line(good, "palette.ts", "Palette"), None);
        for input in [
            "import * as Palette from './palette.ts';",
            "import * as Palette from './palette.ts';\nconst preview = Palette.other;",
            "import * as Palette from './palette.ts';\nconst preview = Palette['pigment'];",
            "import * as Palette from './palette.ts';\nconst preview = Palette?.pigment;",
            "import * as Palette from './palette.ts';\nconst preview = Palette.pigment();",
            "import * as Palette from './palette.ts';\nconst preview = Other.pigment;",
            "import type * as Palette from './palette.ts';\nconst preview = Palette.pigment;",
            "import * as Palette from './palette.ts';\nconst Palette = Palette.pigment;",
            "import * as Palette from './palette.ts';\nconst preview = Palette.pigment",
        ] {
            assert_eq!(typescript_namespace_reference_line(input.as_bytes(), "palette.ts", "pigment"), None, "{input}");
        }
    }

    #[test]
    fn typescript_default_related_requires_same_named_default_and_exact_literal() {
        let sync = b"export default function pigment(shade: number): number {";
        let asynchronous = b"export default async function pigment(): Promise<void> {";
        let named = b"import pigment from './palette.ts';";
        assert_eq!(typescript_default_function_import_line(sync, named, "palette.ts", "pigment"), Some(1));
        assert_eq!(typescript_default_function_import_line(asynchronous, named, "palette.ts", "pigment"), Some(1));
        for import in [
            "import shade from './palette.ts';",
            "import pigment2 from './palette.ts';",
            "import type pigment from './palette.ts';",
            "import { pigment } from './palette.ts';",
            "import pigment, { shade } from './palette.ts';",
            "import pigment from './other.ts';",
            "import pigment from './palette.ts'",
        ] {
            assert_eq!(typescript_default_function_import_line(sync, import.as_bytes(), "palette.ts", "pigment"), None, "{import}");
        }
        for export in [
            "export function pigment(shade: number): number {",
            "export default function (shade: number): number {",
            "export default function pigment(shade: number): number { return shade; }",
            "export default async function pigment(): number {",
            "export default function pigment(shade: Other): number {",
        ] {
            assert_eq!(typescript_default_function_import_line(export.as_bytes(), named, "palette.ts", "pigment"), None, "{export}");
        }
    }

    #[test]
    fn typescript_inline_type_named_import_proves_only_the_exact_type_binding() {
        let import = b"import { makeColor, type Palette as Local, type Shade, } from './palette.ts';";
        assert_eq!(typescript_named_type_import(import, "palette.ts", "Palette"), Some(1));
        assert_eq!(typescript_named_type_import(import, "palette.ts", "Shade"), Some(1));
        assert_eq!(typescript_named_type_import(import, "palette.ts", "Local"), None);
        assert_eq!(typescript_named_type_import(import, "palette.ts", "makeColor"), None);
        assert_eq!(typescript_named_type_import(import, "other.ts", "Palette"), None);
        for line in [
            "import { type Palette, makeColor as Palette } from './palette.ts';",
            "import { Palette as value, type Palette as taste } from './palette.ts';",
            "import { type as Palette } from './palette.ts';",
            "import { type type as Palette } from './palette.ts';",
            "import { type Palette, a, b, c, d } from './palette.ts';",
            "import { type Palette } from './palette.ts'",
            "import { type Palette } from '../palette.ts';",
        ] {
            assert_eq!(typescript_named_type_import(line.as_bytes(), "palette.ts", "Palette"), None, "{line}");
        }
    }

    #[test]
    fn typescript_interface_requires_a_closed_primitive_shape_and_exact_type_only_import() {
        let declaration = b"export interface Palette {\r\n  readonly shade?: string;\r\n  count: number;\r\n}\r\n";
        let import = b"import type { Palette as Local } from './palette.ts';";
        assert_eq!(typescript_interface_import_line(declaration, import, "palette.ts", "Palette"), Some(1));
        assert_eq!(typescript_interface_import_line(declaration, import, "other.ts", "Palette"), None);
        assert_eq!(typescript_interface_import_line(declaration, import, "palette.ts", "palette"), None);
        assert_eq!(typescript_interface_import_line(declaration, import, "palette.ts", "Local"), None);
        assert_eq!(typescript_interface_import_line(declaration, b"import { Palette } from './palette.ts';", "palette.ts", "Palette"), None);
        for text in [
            "export interface Palette extends Base { shade: string; }",
            "export interface Palette<T> { shade: string; }",
            "export interface Palette { shade: Other; }",
            "export interface Palette { shade: string; shade: number; }",
            "export interface Palette { shade: string; call(): void; }",
            "export interface Palette { shade: string; } call();",
            "export interface Palette { shade: string;",
        ] {
            assert!(!typescript_primitive_interface(text.as_bytes(), "Palette"), "{text}");
        }
    }

    #[test]
    fn typescript_alias_requires_a_bounded_primitive_and_exact_type_only_import() {
        let declaration = b"export type pigment = string | number | null;";
        let named = b"import type { pigment as Color } from './palette.ts';";
        assert_eq!(typescript_primitive_alias_import_line(declaration, named, "palette.ts", "pigment"), Some(1));
        assert_eq!(typescript_primitive_alias_import_line(declaration, named, "other.ts", "pigment"), None);
        assert_eq!(typescript_primitive_alias_import_line(declaration, named, "palette.ts", "Color"), None);
        assert_eq!(typescript_primitive_alias_import_line(declaration, b"import { pigment } from './palette.ts';", "palette.ts", "pigment"), None);
        assert_eq!(typescript_primitive_alias_import_line(b"export const pigment: number = 42;", named, "palette.ts", "pigment"), None);
        for text in [
            "export type pigment = string | string;",
            "export type pigment = number | string | boolean | bigint | null;",
            "export type pigment = Other;",
            "export type pigment = typeof value;",
            "export type pigment = string |;",
            "export type pigment = string;",
        ] {
            assert_eq!(typescript_primitive_type_alias(text.as_bytes(), "pigment"), text == "export type pigment = string;", "{text}");
        }
    }

    #[test]
    fn typescript_arrow_header_reuses_strict_typed_function_signature() {
        for text in [
            "export const pigment = (shade: number): number => {",
            "export const pigment = async (shade: number): Promise<number> => {",
            "  export const pigment = () : void => {",
        ] {
            assert!(typescript_arrow_header(text.as_bytes(), "pigment"));
            assert!(!typescript_arrow_header(text.as_bytes(), "pig"));
        }
        for text in [
            "export let pigment = (shade: number): number => {",
            "export const pigment = shade => {",
            "export const pigment = (shade: number) => {",
            "export const pigment = (shade: number = 2): number => {",
            "export const pigment = (shade: number): number => shade;",
            "export const pigment = (shade: number): number => { return shade; }",
            "export const pigment = async (shade: number): number => {",
            "export const pigment = async (shade: number): Promise<Result> => {",
            "export const pigment = (shade: number): number | string => {",
        ] {
            assert!(!typescript_arrow_header(text.as_bytes(), "pigment"), "{text}");
        }
    }

    #[test]
    fn typescript_enum_locations_require_one_closed_bounded_plain_declaration() {
        for text in [
            "export enum pigment { Dark, Light }",
            "export enum pigment {\r\n Dark = -2,\r\n Light = 1,\r\n};\r\n",
        ] {
            assert!(typescript_enum_declaration(text.as_bytes(), "pigment"));
            assert!(!typescript_enum_declaration(text.as_bytes(), "pig"));
        }
        for text in [
            "export enum pigment { Dark = call() }",
            "export enum pigment { Dark = 'x' }",
            "export enum pigment { Dark = 01 }",
            "export enum pigment { Dark, Dark }",
            "export enum pigment { Dark Light }",
            "export enum pigment { Dark, Light",
            "export enum pigment { Dark } call();",
            "export enum pigment { A, B, C, D, E }",
            "export const enum pigment { Dark }",
        ] {
            assert!(!typescript_enum_declaration(text.as_bytes(), "pigment"), "{text}");
        }
    }

    #[test]
    fn typescript_grouped_import_reports_only_requested_original_line() {
        let inline = b"import { other, pigment as color } from './palette.ts';";
        let broken = b"import {\r\n  other,\r\n  pigment as color,\r\n  shade\r\n} from './palette.ts';\r\n";
        assert_eq!(typescript_import_line(inline, "palette.ts", "pigment"), Some(1));
        assert_eq!(typescript_import_line(broken, "palette.ts", "pigment"), Some(3));
        assert_eq!(typescript_import_line(broken, "palette.ts", "color"), None);
        assert_eq!(typescript_import_line(broken, "other.ts", "pigment"), None);
        let duplicate = b"import {\n  pigment as hue,\n  other as hue\n} from './palette.ts';";
        assert_eq!(typescript_import_line(duplicate, "palette.ts", "pigment"), None);
    }

    #[test]
    fn typescript_multiline_import_reports_original_binding_line_without_loosening_target() {
        let prefix = b"import {\r\n  pigment as color\r\n} from './palette.ts';\r\n";
        assert_eq!(typescript_import_line(prefix, "palette.ts", "pigment"), Some(2));
        assert_eq!(typescript_import_line(prefix, "palette.ts", "color"), None);
        assert_eq!(typescript_import_line(prefix, "other.ts", "pigment"), None);
        assert_eq!(typescript_import_line(b"import { pigment } from './palette.ts';", "palette.ts", "pigment"), Some(1));
    }

    #[test]
    fn multiline_export_requires_one_plain_complete_parameter_list() {
        assert!(multiline_function_export(b"export function adjust(\n  good,\n  other\n) {\n", "adjust"));
        assert!(multiline_function_export(b"export async function adjust(\r\n  good\r\n) {\r\n", "adjust"));
        for header in [
            "export function adjust(\n x = 1\n) {",
            "export function adjust(\n x,\n x\n) {",
            "export function adjust(\n x\n y\n) {",
            "export function adjust(\n x,\n) {",
            "export function adjust(\n x\n) { return x; }",
            "export function adjust(\n x\n",
        ] {
            assert!(!multiline_function_export(header.as_bytes(), "adjust"), "{header}");
        }
    }

    #[test]
    fn bounded_multiline_import_requires_exact_literal_and_single_original_binding() {
        for source in [
            b"import {\n  adjust as localAdjust\n} from './zpalette.js';".as_slice(),
            b"import {\r\n  adjust\r\n} from './zpalette.js';\r\n",
        ] {
            assert!(multiline_named_import(source, "zpalette.js", "adjust"));
            assert!(!multiline_named_import(source, "other.js", "adjust"));
            assert!(!multiline_named_import(source, "zpalette.js", "localAdjust"));
        }
        for source in [
            "import {\n  adjust, extra\n} from './zpalette.js';",
            "import {\n  adjust // extra\n} from './zpalette.js';",
            "import {\n  adjust\n} from './zpalette.js'",
            "import {\n  adjust\n} from '../zpalette.js';",
            "import {\n  adjust\n} from './zpalette.js'; tracking();",
            "import {\n\n  adjust\n} from './zpalette.js';",
        ] {
            assert!(!multiline_named_import(source.as_bytes(), "zpalette.js", "adjust"), "{source}");
        }
    }

    #[test]
    fn javascript_const_headers_admit_only_bounded_scalar_literal_declarations() {
        for line in [
            "export const pigment = 17;",
            "export const pigment = null;",
            "export const pigment = false;",
            "export const pigment = 'example_value';",
            "export const pigment = \"another example\";",
        ] {
            assert!(javascript_scalar_const_header(line.as_bytes(), "pigment"));
            assert!(!javascript_scalar_const_header(line.as_bytes(), "pig"));
        }
        for line in [
            "export const pigment = getValue();",
            "export const pigment = 1 + 2;",
            "export const pigment = 01;",
            "export const pigment = false, other = true;",
            "export const pigment = true",
            "export const pigment = true; getValue();",
            "export const pigment = `value`;",
            "export const pigment = ['value'];",
            "export const pigment = 'v'; // extra",
        ] {
            assert!(!javascript_scalar_const_header(line.as_bytes(), "pigment"), "{line}");
        }
    }

    #[test]
    fn typed_const_headers_match_only_exact_literal_declarations() {
        for header in [
            "export const pigment: number = 325;",
            "export const pigment\t: number = -3;",
            "  export const pigment: boolean = false;",
        ] {
            assert!(typescript_scalar_const_header(header.as_bytes(), "pigment"));
            assert!(!typescript_scalar_const_header(header.as_bytes(), "pig"));
        }
        for header in [
            "export const pigment = 3;",
            "export let pigment: number = 3;",
            "export const pigment: number = 01;",
            "export const pigment: number = 3",
            "export const pigment: number = call();",
            "export const pigment: number = 3 + 4;",
            "export const pigment: number = true;",
            "export const pigment: boolean = Boolean(1);",
            "export const pigment: number = 3; tracking();",
            "export const pigment: string = 'unsafe';",
        ] {
            assert!(
                !typescript_scalar_const_header(header.as_bytes(), "pigment"),
                "{header}"
            );
        }
    }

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
    fn typescript_header_proves_location_without_signature() {
        assert!(
            typescript_function_header(
                b"export function pigment(shade: number): number {",
                "pigment"
            )
            .is_some()
        );
        assert!(
            typescript_function_header(b"export function pigment() : void {", "pigment")
                .is_some()
        );
        for row in [
            "export function pigment(shade: number): number { return shade; }",
            "export function pigment(shade: number = 2): number {",
            "export function pigment(shade: number, shade: number): number {",
            "export function pigment(shade?: number): number {",
            "export function pigment(shade: Color): Color {",
            "export function pigment(): number | string {",
            "export function pigment(shade): number {",
            "export declare function pigment(shade: number): number;",
        ] {
            assert!(
                typescript_function_header(row.as_bytes(), "pigment").is_none(),
                "{row}"
            );
        }
    }

    #[test]
    fn typescript_async_header_requires_a_complete_literal_primitive_promise() {
        for header in [
            "export async function pigment(shade: number): Promise<number> {",
            "  export async function pigment(): Promise< void > {",
            "export async function pigment(ok: boolean): Promise<boolean> {",
        ] {
            assert!(typescript_function_header(header.as_bytes(), "pigment").is_some());
            assert!(typescript_function_header(header.as_bytes(), "pig").is_none());
        }
        for header in [
            "export async function pigment(shade: Color): Promise<number> {",
            "export async function pigment(shade: number = 1): Promise<number> {",
            "export async function pigment(): number {",
            "export async function pigment(): Promise<Shade> {",
            "export async function pigment(): Promise<Promise<number>> {",
            "export async function pigment(): Promise<number | string> {",
            "export function pigment(): Promise<number> {",
            "export async function pigment(): Promise<number> { return 2; }",
            "export async function pigment(): Promise<void>;",
        ] {
            assert!(typescript_function_header(header.as_bytes(), "pigment").is_none(), "{header}");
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
