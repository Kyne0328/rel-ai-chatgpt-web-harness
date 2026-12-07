//! Restricted, source-only counterpart to tagged structural cross-file
//! definition/references, structural hover fallback and direct cross-file trace.
//! Scope comes only from the existing immutable file grant.
use crate::{inspect_syntax::bounded_file, released_symbol::inspect_owned_parse};
use proc_macro2::Span;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use syn::{Expr, ExprCall, Item, PathArguments, Visibility, spanned::Spanned, visit::Visit};

pub(crate) const NAME: &str = "relai_inspect";
pub(crate) const MAX_BYTES: u64 = crate::released_symbol::MAX_FILE_BYTES;
pub(crate) const DEFINITION: &str = "definition";
const HOVER: &str = "hover";
pub(crate) const REFERENCES: &str = "references";
pub(crate) const TRACE: &str = "trace";
pub(crate) const MAX_TRACE_FILE_BYTES: u64 = MAX_BYTES;
const MAX_TRACE_BYTES: usize = MAX_TRACE_FILE_BYTES as usize * MAX_FILES;
const REFUSED: &str = "Qualified Rust navigation unavailable. Select a proved explicit crate module call within the exact local file grant.";
const MAX_FILES: usize = 8;
const MAX_RESULTS: usize = 200;
const MAX_CALLS: usize = 256;

fn name(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn crate_root(paths: &BTreeSet<String>) -> Option<&str> {
    if !(2..=MAX_FILES).contains(&paths.len())
        || paths.contains("src/main.rs") == paths.contains("src/lib.rs")
    {
        return None;
    }
    let root = if paths.contains("src/lib.rs") {
        "src/lib.rs"
    } else {
        "src/main.rs"
    };
    paths
        .iter()
        .all(|p| {
            crate::released_read::ordinary(p)
                && p.strip_prefix("src/")
                    .and_then(|p| p.strip_suffix(".rs"))
                    .is_some_and(name)
        })
        .then_some(root)
}
pub(crate) fn available(paths: &BTreeSet<String>) -> bool {
    crate_root(paths).is_some()
}

pub(crate) fn handles(paths: &BTreeSet<String>, args: &Map<String, Value>) -> bool {
    available(paths)
        && match args.get("action").and_then(Value::as_str) {
            Some(DEFINITION | REFERENCES | HOVER) => true,
            Some(TRACE) => paths.len() >= 3,
            _ => false,
        }
}

pub(crate) fn augment(base: Option<Value>, siblings: usize) -> Value {
    let mut tool = base.unwrap_or_else(|| json!({
        "name":NAME,"title":"Inspect Code Relationships","description":"",
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
    }));
    let old = tool["inputSchema"].clone();
    let mut actions = old["properties"]["action"]["enum"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    actions.extend([json!(DEFINITION), json!(REFERENCES), json!(HOVER)]);
    if siblings >= 3 {
        actions.push(json!(TRACE));
    }
    let mut fields = old["properties"].as_object().cloned().unwrap_or_default();
    let coordinate = json!({"type":"integer","minimum":1,"maximum":10000000});
    let branch_props = json!({"workspace":{"type":"string"},"action":{"enum":[DEFINITION,REFERENCES,HOVER]},
        "symbol":{"type":"string","minLength":1,"maxLength":64,"pattern":"^[a-z][a-z0-9_]*$"},
        "path":{"type":"string","minLength":1,"maxLength":80},"line":coordinate,"column":coordinate,
        "maxResults":{"type":"number","minimum":1,"maximum":1000}});
    for (k, v) in branch_props.as_object().expect("literal properties") {
        fields.insert(k.clone(), v.clone());
    }
    fields.insert("action".into(), json!({"type":"string","enum":actions}));
    let branch = json!({"type":"object","additionalProperties":false,
        "required":["workspace","action","symbol","path","line","column"],"properties":branch_props,
        "if":{"properties":{"action":{"enum":[DEFINITION,HOVER]}}},"then":{"not":{"required":["maxResults"]}}});
    let mut modes = vec![branch];
    if siblings >= 3 {
        modes.push(json!({"type":"object","additionalProperties":false,
        "required":["workspace","action","symbol"],"properties":{
            "workspace":fields["workspace"],"action":{"type":"string","const":TRACE},
            "symbol":fields["symbol"],"maxResults":fields["maxResults"]
        }}));
    }
    if !old.is_null() {
        modes.push(old);
    }
    tool["description"] = json!(format!(
        "{} Local stdio definition/references admit only an exact anchored crate::module::function call in a bounded Rust root and ordinary sibling file grant. Definition and caller-anchored References also recognize spaces or tabs around the same-line separator tokens, not comments, line breaks, or different path forms. Declaration-anchored References and trace still require compact separators. One exact private named use crate::module::function can also navigate from its import name or literal bare call, with no aliases, shadowing, mixed call forms, or retargeting. References also admit the exact declaration identifier to follow both verified call forms to the same function. Returns structural positions, not source, semantic/module resolution or full project references. Hover returns only the declaration location from an exact qualified call or the declaration's own name when the approved files prove a direct qualified caller. It does not return an inferred type, signature, or language-server result.",
        tool["description"].as_str().unwrap_or_default()
    ));
    if siblings >= 3 {
        tool["description"] = json!(format!(
            "{} Trace a unique simple symbol in a 3–8 file approved Rust sibling grant. Confirm only explicit qualified direct call positions and prioritize exact reads of the declaration then callers. Incomplete project evidence. No import/test expansion, resolution or source bodies.",
            tool["description"].as_str().unwrap_or_default()
        ));
    }
    tool["inputSchema"] = json!({"type":"object","required":["workspace","action"],"additionalProperties":false,
        "properties":fields,"oneOf":modes});
    tool
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Point(usize, usize);
struct Source<'a> {
    text: &'a str,
    starts: Vec<usize>,
}
impl<'a> Source<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            starts: std::iter::once(0)
                .chain(text.match_indices('\n').map(|(i, _)| i + 1))
                .collect(),
        }
    }
    fn point(&self, byte: usize) -> Option<Point> {
        let row = self.starts.partition_point(|off| *off <= byte);
        let before = self
            .text
            .get(*self.starts.get(row.checked_sub(1)?)?..byte)?;
        Some(Point(row, before.encode_utf16().count() + 1))
    }
    fn span(&self, span: Span) -> Option<(Point, Point, &'a str)> {
        let span = span.byte_range();
        Some((
            self.point(span.start)?,
            self.point(span.end)?,
            self.text.get(span)?,
        ))
    }
}
#[derive(Clone)]
struct Use {
    module: String,
    call: Point,
    terminal: Point,
}

struct NamedImport {
    module: String,
    terminal: Point,
}

// The existing AST already verifies these exact three segments. Only
// Definition and caller-anchored References can admit horizontal trivia
// adjacent to the same two literal
// separators. Do not remove internal whitespace, comments, or newlines.
fn horizontal_qualified_path(spelling: &str, module: &str, symbol: &str) -> bool {
    let mut parts = spelling.split("::");
    ["crate", module, symbol].into_iter().all(|label| {
        parts
            .next()
            .is_some_and(|part| part.trim_matches([' ', '\t']) == label)
    }) && parts.next().is_none()
}

struct Scan<'s, 'a> {
    source: &'s Source<'a>,
    symbol: &'s str,
    horizontal_separators: bool,
    uses: Vec<Use>,
    trace_idents: Option<BTreeSet<Point>>,
    imported: Option<&'s NamedImport>,
    invalid: bool,
}
impl<'ast> Visit<'ast> for Scan<'_, '_> {
    // No nested declarations, attributes, macro expansion, or generated targets.
    fn visit_item(&mut self, _: &'ast Item) {
        self.invalid = true;
    }
    fn visit_attribute(&mut self, _: &'ast syn::Attribute) {
        self.invalid = true;
    }
    fn visit_macro(&mut self, _: &'ast syn::Macro) {
        self.invalid = true;
    }
    fn visit_ident(&mut self, ident: &'ast syn::Ident) {
        if ident != self.symbol {
            return;
        }
        if let Some(seen) = &mut self.trace_idents {
            match self.source.span(ident.span()) {
                Some((position, _, spelling))
                    if spelling == self.symbol && seen.len() <= MAX_CALLS =>
                {
                    seen.insert(position);
                }
                _ => self.invalid = true,
            }
        }
    }
    fn visit_expr_call(&mut self, expr: &'ast ExprCall) {
        if let Expr::Path(path) = expr.func.as_ref() {
            let segs = path.path.segments.iter().collect::<Vec<_>>();
            if let ([seg], Some(named)) = (segs.as_slice(), self.imported)
                && seg.ident == self.symbol
            {
                let observed = self.source.span(seg.ident.span());
                if path.qself.is_some()
                    || path.path.leading_colon.is_some()
                    || !matches!(seg.arguments, PathArguments::None)
                    || self.uses.len() >= MAX_CALLS
                    || !matches!(observed, Some((_, _, spelling)) if spelling == self.symbol)
                {
                    self.invalid = true;
                    return;
                }
                let (call, _, _) = observed.expect("exact named use");
                self.uses.push(Use {
                    module: named.module.clone(),
                    call,
                    terminal: call,
                });
            }
            if let [first, second, third] = segs.as_slice()
                && first.ident == "crate"
                && third.ident == self.symbol
                && name(&second.ident.to_string())
            {
                if path.qself.is_some()
                    || path.path.leading_colon.is_some()
                    || !segs
                        .iter()
                        .all(|seg| matches!(seg.arguments, PathArguments::None))
                    || self.uses.len() >= MAX_CALLS
                {
                    self.invalid = true;
                    return;
                }
                let module = second.ident.to_string();
                let complete = format!("crate::{module}::{}", self.symbol);
                let exact = self
                    .source
                    .span(path.span())
                    .zip(self.source.span(third.ident.span()));
                let Some(((call, _, spelling), (terminal, _, lexeme))) = exact else {
                    self.invalid = true;
                    return;
                };
                let supported_spelling = spelling == complete
                    || (self.horizontal_separators
                        && horizontal_qualified_path(spelling, &module, self.symbol));
                if !supported_spelling || lexeme != self.symbol || terminal.0 != call.0 {
                    self.invalid = true;
                    return;
                }
                self.uses.push(Use {
                    module,
                    call,
                    terminal,
                });
            }
        }
        syn::visit::visit_expr_call(self, expr);
    }
}

struct FileFacts {
    mods: BTreeSet<String>,
    declaration: Option<(Point, Point)>,
    declaration_ident: Option<Point>,
    uses: Vec<Use>,
    named: Option<NamedImport>,
}

fn named_import(
    source: &Source<'_>,
    item: &syn::ItemUse,
    symbol: &str,
) -> Result<NamedImport, &'static str> {
    // Only one exact private named import. No alias, group, re-export, wildcard,
    // attribute, external crate, inline module, or derived file path.
    if !item.attrs.is_empty()
        || !matches!(item.vis, Visibility::Inherited)
        || item.leading_colon.is_some()
    {
        return Err(REFUSED);
    }
    let syn::UseTree::Path(origin) = &item.tree else {
        return Err(REFUSED);
    };
    let syn::UseTree::Path(module) = origin.tree.as_ref() else {
        return Err(REFUSED);
    };
    let syn::UseTree::Name(name_part) = module.tree.as_ref() else {
        return Err(REFUSED);
    };
    let module = module.ident.to_string();
    if origin.ident != "crate" || !name(&module) || name_part.ident != symbol {
        return Err(REFUSED);
    }
    let (_, _, full) = source.span(item.tree.span()).ok_or(REFUSED)?;
    let (terminal, _, spelling) = source.span(name_part.ident.span()).ok_or(REFUSED)?;
    if full != format!("crate::{module}::{symbol}") || spelling != symbol {
        return Err(REFUSED);
    }
    Ok(NamedImport { module, terminal })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScanMode {
    CallerReferences,
    Definition,
    Trace,
    DeclarationReferences,
}

fn facts(text: &str, symbol: &str, root: bool, mode: ScanMode) -> Result<FileFacts, &'static str> {
    let parsed = bounded_file(text).map_err(|_| REFUSED)?;
    if !parsed.attrs.is_empty() {
        return Err(REFUSED);
    }
    let source = Source::new(text);
    let mut named = None;
    for item in &parsed.items {
        if let Item::Use(item) = item {
            if mode == ScanMode::Trace || named.is_some() {
                return Err(REFUSED);
            }
            named = Some(named_import(&source, item, symbol)?);
        }
    }
    let strict =
        matches!(mode, ScanMode::Trace | ScanMode::DeclarationReferences) || named.is_some();
    let mut result = FileFacts {
        mods: BTreeSet::new(),
        declaration: None,
        declaration_ident: None,
        uses: Vec::new(),
        named: None,
    };
    let mut names = BTreeSet::new();
    let mut scan = Scan {
        source: &source,
        symbol,
        horizontal_separators: mode == ScanMode::Definition
            || (mode == ScanMode::CallerReferences && named.is_none()),
        uses: Vec::new(),
        trace_idents: strict.then(BTreeSet::new),
        imported: named.as_ref(),
        invalid: false,
    };
    for item in &parsed.items {
        match item {
            Item::Mod(m)
                if root
                    && m.attrs.is_empty()
                    && m.content.is_none()
                    && m.unsafety.is_none()
                    && name(&m.ident.to_string()) =>
            {
                if !names.insert(m.ident.to_string()) {
                    return Err(REFUSED);
                }
                if strict && m.ident == symbol {
                    return Err(REFUSED);
                }
                result.mods.insert(m.ident.to_string());
            }
            Item::Use(_) if named.is_some() => {}
            Item::Fn(f) if f.attrs.is_empty() && name(&f.sig.ident.to_string()) => {
                if !names.insert(f.sig.ident.to_string()) {
                    return Err(REFUSED);
                }
                if f.sig.ident == symbol {
                    if root
                        || named.is_some()
                        || !matches!(f.vis, Visibility::Public(_))
                        || f.sig.abi.is_some()
                        || f.sig.asyncness.is_some()
                        || !matches!(f.sig.safety, syn::Safety::Default)
                        || !f.sig.generics.params.is_empty()
                        || f.sig.generics.where_clause.is_some()
                    {
                        return Err(REFUSED);
                    }
                    let (start, end, _) = source.span(f.span()).ok_or(REFUSED)?;
                    let (ident, _, lexeme) = source.span(f.sig.ident.span()).ok_or(REFUSED)?;
                    result.declaration_ident = Some(ident);
                    if lexeme != symbol {
                        return Err(REFUSED);
                    }
                    result.declaration = Some((start, end));
                }
                if strict {
                    scan.visit_item_fn(f);
                } else {
                    scan.visit_block(&f.block);
                }
            }
            _ => return Err(REFUSED),
        }
    }
    if scan.invalid {
        return Err(REFUSED);
    }
    if let Some(seen) = scan.trace_idents {
        // Do not present an unqualified call, binding, method, other shape or
        // signature reference as one of the observed literal qualified uses.
        let mut admitted = scan
            .uses
            .iter()
            .map(|u| u.terminal)
            .collect::<BTreeSet<_>>();
        admitted.extend(result.declaration_ident);
        if seen != admitted {
            return Err(REFUSED);
        }
    }
    result.uses = scan.uses;
    result.named = named;
    Ok(result)
}

fn test_path(path: &str) -> bool {
    // Admitted paths are direct ASCII src/ leaves; only the tagged filename
    // word check can match for this path/language subset.
    path.rsplit('/')
        .next()
        .unwrap_or_default()
        .split(['.', '_', '-'])
        .any(|word| matches!(word, "test" | "spec"))
}

fn descriptor(path: &str, symbol: &str, coordinates: (Point, Point), bytes: &str) -> Value {
    let (a, b) = coordinates;
    json!({"name":symbol,"qualifiedName":symbol,"kind":"function","language":"rust","test":test_path(path),
        "path":path,"line":a.0,"column":a.1,"endLine":b.0,"endColumn":b.1,
        "sourceSha256":format!("{:x}",Sha256::digest(bytes.as_bytes()))})
}

pub(crate) fn call(
    args: &Map<String, Value>,
    alias: &str,
    paths: &BTreeSet<String>,
    mut read: impl FnMut(&str) -> Option<Vec<u8>>,
) -> Result<Value, &'static str> {
    let root = crate_root(paths).ok_or(REFUSED)?;
    if args.keys().any(|k| {
        !matches!(
            k.as_str(),
            "workspace" | "action" | "symbol" | "path" | "line" | "column" | "maxResults"
        )
    }) || args.get("workspace").and_then(Value::as_str) != Some(alias)
    {
        return Err(REFUSED);
    }
    let op = args
        .get("action")
        .and_then(Value::as_str)
        .filter(|s| {
            matches!(*s, DEFINITION | REFERENCES | HOVER) || (*s == TRACE && paths.len() >= 3)
        })
        .ok_or(REFUSED)?;
    let trace = op == TRACE;
    if trace
        && ["path", "line", "column"]
            .iter()
            .any(|key| args.contains_key(*key))
    {
        return Err(REFUSED);
    }
    let sym = args
        .get("symbol")
        .and_then(Value::as_str)
        .filter(|p| name(p))
        .ok_or(REFUSED)?;
    let coordinate = |key| {
        args.get(key)
            .and_then(Value::as_f64)
            .filter(|n| n.fract() == 0.0 && (1.0..=10_000_000.0).contains(n))
            .map(|n| n as usize)
            .ok_or(REFUSED)
    };
    let anchored = if trace {
        None
    } else {
        let path = args
            .get("path")
            .and_then(Value::as_str)
            .filter(|p| paths.contains(*p))
            .ok_or(REFUSED)?;
        Some((path, Point(coordinate("line")?, coordinate("column")?)))
    };
    let budget = match args.get("maxResults") {
        Some(v) if op == REFERENCES || trace => v
            .as_f64()
            .filter(|n| (1.0..=1000.0).contains(n))
            .map(|n| (n.floor() as usize).min(MAX_RESULTS))
            .ok_or(REFUSED)?,
        Some(_) => return Err(REFUSED),
        None => MAX_RESULTS,
    };
    let mut snapshots = BTreeMap::new();
    let mut left = MAX_TRACE_BYTES;
    for path in paths {
        let bytes = read(path).ok_or(REFUSED)?;
        if bytes.len() as u64
            > if trace {
                MAX_TRACE_FILE_BYTES
            } else {
                MAX_BYTES
            }
            || bytes.contains(&0)
        {
            return Err(REFUSED);
        }
        if trace {
            left = left.checked_sub(bytes.len()).ok_or(REFUSED)?;
        }
        snapshots.insert(
            path.as_str(),
            String::from_utf8(bytes).map_err(|_| REFUSED)?,
        );
    }
    // Check the already-approved anchor before deciding whether to apply the
    // stricter declaration-to-callers scan. Legacy caller anchors reuse their
    // positional result; the declaration anchor alone needs a second pass over
    // the same owned bytes. No second read or new file is opened.
    let mut observations = BTreeMap::new();
    let declaration_anchor = if let (REFERENCES | HOVER, Some((path, anchor))) = (op, anchored) {
        let snapshot = snapshots.get(path).ok_or(REFUSED)?;
        let positional = inspect_owned_parse::once(REFUSED, || {
            facts(snapshot, sym, path == root, ScanMode::CallerReferences)
        })?;
        let is_declaration = positional.declaration_ident == Some(anchor);
        if !is_declaration {
            observations.insert(path, positional);
        }
        is_declaration
    } else {
        false
    };
    let mode = if declaration_anchor {
        ScanMode::DeclarationReferences
    } else if trace {
        ScanMode::Trace
    } else if op == DEFINITION {
        ScanMode::Definition
    } else {
        ScanMode::CallerReferences
    };
    // Span-bearing parser state is created and retired separately per input.
    // Carry only owned confirmed points across the worker join.
    for (&path, snapshot) in &snapshots {
        if observations.contains_key(path) {
            continue;
        }
        let result =
            inspect_owned_parse::once(REFUSED, || facts(snapshot, sym, path == root, mode))?;
        observations.insert(path, result);
    }
    let modules = paths
        .iter()
        .filter(|p| p.as_str() != root)
        .map(|p| (p[4..p.len() - 3].to_owned(), p.as_str()))
        .collect::<BTreeMap<_, _>>();
    if observations[root].mods != modules.keys().cloned().collect() {
        return Err(REFUSED);
    }
    if trace {
        return trace_observation(alias, sym, budget, &modules, &observations, &snapshots);
    }
    let (anchored, anchor) = anchored.ok_or(REFUSED)?;
    if declaration_anchor {
        return declaration_navigation(
            alias,
            op,
            sym,
            budget,
            anchored,
            anchor,
            &modules,
            &observations,
            &snapshots,
        );
    }
    if observations.values().any(|row| row.named.is_some()) {
        if op == HOVER {
            return Err(REFUSED);
        }
        return named_navigation(
            alias,
            op,
            sym,
            budget,
            anchored,
            anchor,
            &modules,
            &observations,
            &snapshots,
        );
    }
    let uses = &observations[anchored].uses;
    let mut at = uses
        .iter()
        .filter(|u| u.call == anchor || u.terminal == anchor);
    let active = at.next().ok_or(REFUSED)?;
    if at.next().is_some() {
        return Err(REFUSED);
    }
    let module = &active.module;
    let declared = *modules.get(module).ok_or(REFUSED)?;
    let coordinates = observations[declared].declaration.ok_or(REFUSED)?;
    // Refuse even a second granted public declaration of the same simple name:
    // do not present a partial/ambiguous stock qualified lookup as unique.
    if observations
        .values()
        .filter(|item| item.declaration.is_some())
        .count()
        != 1
    {
        return Err(REFUSED);
    }
    let mut payload = json!({"ok":true,"workspace":alias,"action":op,"symbol":sym,
        "definitions":[descriptor(declared,sym,coordinates,&snapshots[declared])],
        "anchor":{"path":anchored,"line":anchor.0,"column":anchor.1,
            "classification":if active.call==anchor {"call"}else{"usage"}},
        "coverage":"explicitQualifiedRustSiblingFileGrant","syntaxOnly":true,
        "semanticResolution":false,"completeRepositoryEvidence":false,
        "languageServerAttempted":false});
    if matches!(op, DEFINITION | HOVER) {
        payload["definitionCount"] = json!(1);
        payload["fallbackResultKind"] = json!("symbol");
    } else {
        let mut sites = observations
            .iter()
            .flat_map(|(&path, row)| {
                row.uses
                    .iter()
                    .filter(|u| &u.module == module)
                    .map(move |u| (path, u.call, u.terminal))
            })
            .collect::<Vec<_>>();
        sites.sort_unstable();
        if sites.len() > MAX_CALLS {
            return Err(REFUSED);
        }
        let count = sites.len();
        // Stock emits a call occurrence at the whole function path and a
        // separate lexical use at the terminal identifier; calls sort first.
        let projected = sites
            .iter()
            .map(|(p, start, _)| (*p, *start, "call"))
            .chain(sites.iter().map(|(p, _, end)| (*p, *end, "usage")))
            .take(budget)
            .map(|(p, pt, c)| {
                json!({"path":p,"line":pt.0,"column":pt.1,"classification":c,
                "language":"rust","test":test_path(p)})
            })
            .collect::<Vec<_>>();
        payload["items"] = json!(projected);
        payload["callCount"] = json!(count);
        payload["matchCount"] = json!(count * 2);
        payload["referenceCount"] = json!(count * 2);
        payload["truncated"] = json!(count * 2 > budget);
    }
    Ok(
        json!({"isError":false,"content":[{"type":"text","text":"Qualified Rust navigation within the exact granted files. Structural positions only; no language server, source excerpt, or complete repository reference claim."}],"structuredContent":payload}),
    )
}

#[allow(clippy::too_many_arguments)]
fn declaration_navigation(
    alias: &str,
    op: &str,
    sym: &str,
    budget: usize,
    target: &str,
    anchor: Point,
    modules: &BTreeMap<String, &str>,
    observations: &BTreeMap<&str, FileFacts>,
    snapshots: &BTreeMap<&str, String>,
) -> Result<Value, &'static str> {
    let (module, _) = modules
        .iter()
        .find(|(_, path)| **path == target)
        .ok_or(REFUSED)?;
    let coordinates = observations[target].declaration.ok_or(REFUSED)?;
    if observations
        .values()
        .filter(|row| row.declaration.is_some())
        .count()
        != 1
    {
        return Err(REFUSED);
    }
    let mut calls = Vec::new();
    let mut usages = Vec::new();
    let mut call_lines = BTreeSet::new();
    for (&path, row) in observations {
        if (op == HOVER && row.named.is_some())
            || row
                .named
                .as_ref()
                .is_some_and(|import| import.module != *module)
            || (path == target && (!row.uses.is_empty() || row.named.is_some()))
        {
            return Err(REFUSED);
        }
        for call in &row.uses {
            // The tagged index orders by role, file and line. Multiple calls
            // on one line have no specified tie break; do not claim that order.
            if call.module != *module
                || calls.len() >= MAX_CALLS
                || !call_lines.insert((path, call.call.0))
            {
                return Err(REFUSED);
            }
            calls.push((path, call.call));
            if call.call != call.terminal {
                usages.push((path, call.terminal));
            }
        }
    }
    if calls.is_empty() {
        return Err(REFUSED);
    }
    if op == HOVER {
        return Ok(json!({"isError":false,"content":[{"type":"text",
            "text":"Located the exact Rust declaration in the granted files. Structural fallback only; no language server, source excerpt, or inferred type."}],
            "structuredContent":{
                "ok":true,"workspace":alias,"action":HOVER,"symbol":sym,
                "definitions":[descriptor(target,sym,coordinates,&snapshots[target])],
                "definitionCount":1,"fallbackResultKind":"symbol",
                "anchor":{"path":target,"line":anchor.0,"column":anchor.1,"classification":"declaration"},
                "coverage":"explicitQualifiedRustSiblingFileGrant","syntaxOnly":true,
                "completeRepositoryEvidence":false,"semanticResolution":false,"languageServerAttempted":false
            }
        }));
    }
    calls.sort_unstable();
    usages.sort_unstable();
    let total = calls.len() + usages.len();
    let items = calls
        .iter()
        .map(|(p, pt)| (*p, *pt, "call"))
        .chain(usages.iter().map(|(p, pt)| (*p, *pt, "usage")))
        .take(budget)
        .map(|(path, pt, classification)| {
            json!({
                "path":path,"line":pt.0,"column":pt.1,"classification":classification,
                "language":"rust","test":test_path(path)
            })
        })
        .collect::<Vec<_>>();
    let payload = json!({
        "ok":true,"workspace":alias,"action":REFERENCES,"symbol":sym,
        "definitions":[descriptor(target,sym,coordinates,&snapshots[target])],
        "anchor":{"path":target,"line":anchor.0,"column":anchor.1,"classification":"declaration"},
        "items":items,"callCount":calls.len(),"matchCount":total,"referenceCount":total,
        "truncated":total > budget,
        "coverage":"explicitRustDeclarationCallerFileGrant","syntaxOnly":true,
        "completeRepositoryEvidence":false,"semanticResolution":false,"languageServerAttempted":false,
        "notInspected":["otherFiles","repositoryIndex","symbolBindings","sourceExcerpts"]
    });
    Ok(json!({"isError":false,"content":[{"type":"text",
        "text":"Direct callers of the selected Rust declaration within the approved files. Positions only, not full project references or semantic binding evidence."}],
        "structuredContent":payload}))
}

#[allow(clippy::too_many_arguments)]
fn named_navigation(
    alias: &str,
    op: &str,
    sym: &str,
    budget: usize,
    anchored: &str,
    anchor: Point,
    modules: &BTreeMap<String, &str>,
    observations: &BTreeMap<&str, FileFacts>,
    snapshots: &BTreeMap<&str, String>,
) -> Result<Value, &'static str> {
    let bound = observations[anchored].named.as_ref().ok_or(REFUSED)?;
    let target = *modules.get(&bound.module).ok_or(REFUSED)?;
    let coordinates = observations[target].declaration.ok_or(REFUSED)?;
    if observations
        .values()
        .filter(|row| row.declaration.is_some())
        .count()
        != 1
    {
        return Err(REFUSED);
    }
    let classification = if anchor == bound.terminal {
        "import"
    } else if observations[anchored]
        .uses
        .iter()
        .any(|u| u.call == anchor && u.call == u.terminal)
    {
        "call"
    } else {
        return Err(REFUSED);
    };
    let mut occurrences = Vec::new();
    for (&path, row) in observations {
        match &row.named {
            Some(named) if named.module == bound.module && path != target => {}
            None if row.uses.is_empty() => continue,
            _ => return Err(REFUSED),
        }
        for call in &row.uses {
            // Never infer a call from an import alone. The stock native subset
            // supplies one occurrence per bare call, not a duplicate usage.
            if call.call != call.terminal
                || call.module != bound.module
                || occurrences.len() >= MAX_CALLS
            {
                return Err(REFUSED);
            }
            occurrences.push((path, call.call));
        }
    }
    if occurrences.is_empty() {
        return Err(REFUSED);
    }
    occurrences.sort_unstable();
    let mut value = json!({"ok":true,"workspace":alias,"action":op,"symbol":sym,
        "definitions":[descriptor(target,sym,coordinates,&snapshots[target])],
        "anchor":{"path":anchored,"line":anchor.0,"column":anchor.1,"classification":classification},
        "coverage":"explicitNamedRustSiblingImportGrant","syntaxOnly":true,
        "semanticResolution":false,"completeRepositoryEvidence":false,"languageServerAttempted":false,
        "notInspected":["otherFiles","repositoryIndex","symbolBindings","sourceExcerpts"]});
    if op == DEFINITION {
        value["definitionCount"] = json!(1);
        value["fallbackResultKind"] = json!("symbol");
    } else {
        let items = occurrences.iter().take(budget).map(|(p, pt)| json!({
            "path":p,"line":pt.0,"column":pt.1,"classification":"call","language":"rust","test":test_path(p)
        })).collect::<Vec<_>>();
        value["items"] = json!(items);
        for field in ["callCount", "referenceCount", "matchCount"] {
            value[field] = json!(occurrences.len());
        }
        value["truncated"] = json!(occurrences.len() > budget);
    }
    Ok(json!({"isError":false,"content":[{"type":"text",
        "text":"Exact named-import and bare-call positions in the approved Rust files. No source excerpts or semantic binding claims."}],
        "structuredContent":value}))
}

fn trace_observation(
    alias: &str,
    sym: &str,
    budget: usize,
    modules: &BTreeMap<String, &str>,
    observations: &BTreeMap<&str, FileFacts>,
    snapshots: &BTreeMap<&str, String>,
) -> Result<Value, &'static str> {
    let mut defs = observations
        .iter()
        .filter_map(|(&path, f)| f.declaration.map(|d| (path, d)));
    let (target, coordinates) = defs.next().ok_or(REFUSED)?;
    if defs.next().is_some() {
        return Err(REFUSED);
    }
    let module = modules
        .iter()
        .find(|(_, path)| **path == target)
        .map(|(label, _)| label)
        .ok_or(REFUSED)?;
    let mut sites = Vec::new();
    let mut callers = BTreeSet::new();
    for (&path, row) in observations {
        for at in &row.uses {
            if &at.module != module || path == target || sites.len() >= MAX_CALLS {
                return Err(REFUSED);
            }
            callers.insert(path);
            sites.push((path, at.call, at.terminal));
        }
    }
    if callers.len() < 2 {
        return Err(REFUSED);
    }
    sites.sort_unstable();
    let rows = sites
        .iter()
        .map(|(p, pt, _)| (*p, *pt, "call"))
        .chain(sites.iter().map(|(p, _, pt)| (*p, *pt, "usage")))
        .take(budget)
        .map(|(path, pt, kind)| {
            json!({"path":path,"line":pt.0,"column":pt.1,
            "classification":kind,"language":"rust","test":test_path(path)})
        })
        .collect::<Vec<_>>();
    let direct = rows.iter().take(sites.len()).cloned().collect::<Vec<_>>();
    let mut seen = BTreeSet::from([target]);
    let order = std::iter::once(target)
        .chain(
            sites
                .iter()
                .take(direct.len())
                .filter_map(|(path, ..)| seen.insert(*path).then_some(*path)),
        )
        .take(budget)
        .collect::<Vec<_>>();
    let response = json!({"ok":true,"workspace":alias,"action":TRACE,"symbol":sym,
        "definitions":[descriptor(target,sym,coordinates,&snapshots[target])],"definitionPaths":[target],
        "directCallers":direct,"references":rows,
        "recommendedReadOrder":order,"summary":{"definitions":1,"directCalls":direct.len()},
        "truncated":sites.len()*2>budget,"coverage":"explicitQualifiedRustSiblingFileGrant",
        "syntaxOnly":true,"semanticResolution":false,"completeRepositoryEvidence":false,
        "languageServerAttempted":false,"notInspected":["otherFiles","repositoryIndex","symbolBindings",
            "transitiveImpact","imports","relatedSymbols","affectedTests","sourceExcerpts"],
        "next":"Read the exact granted declaration and direct caller ranges in recommendedReadOrder."});
    let written = serde_json::to_vec(&response).map_err(|_| REFUSED)?.len();
    if written > 120 * 1024 {
        return Err(REFUSED);
    }
    Ok(json!({"isError":false,"content":[{"type":"text",
        "text":"Scoped direct Rust calls from the selected file snapshots. No repository graph was used and no source excerpt is returned."}],
        "structuredContent":response}))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = "src/lib.rs";
    const TARGET: &str = "src/pricing.rs";
    const VIEW: &str = "src/view.rs";
    const SYMBOL: &str = "quote";
    const ROOT_TEXT: &str =
        "mod pricing;\r\nmod view;\r\nfn root() { /* 🦀 */ crate::pricing::quote(); }\r\n";
    const TARGET_TEXT: &str = "pub fn quote() { let _ = \"body never returned\"; }\n";
    const VIEW_TEXT: &str = "pub fn show() { crate::pricing::quote(); }\n";

    fn grant() -> BTreeSet<String> {
        [ROOT, TARGET, VIEW]
            .into_iter()
            .map(str::to_owned)
            .collect()
    }
    fn fixture(op: &str, terminal: bool) -> Value {
        let line = ROOT_TEXT.lines().nth(2).unwrap();
        let part = if terminal { SYMBOL } else { "crate::" };
        let col = line[..line.find(part).unwrap()].encode_utf16().count() + 1;
        json!({"workspace":"fixture","action":op,"symbol":SYMBOL,"path":ROOT,"line":3,"column":col})
    }
    fn data(path: &str) -> Option<Vec<u8>> {
        Some(
            match path {
                ROOT => ROOT_TEXT,
                TARGET => TARGET_TEXT,
                VIEW => VIEW_TEXT,
                _ => panic!("Any derived or ungranted file is out of scope"),
            }
            .as_bytes()
            .to_vec(),
        )
    }

    #[test]
    fn whole_path_call_and_terminal_usage_are_distinct_and_reference_rows_are_bounded_exactly() {
        let request = fixture(DEFINITION, true);
        let result = call(request.as_object().unwrap(), "fixture", &grant(), data).unwrap();
        let value = &result["structuredContent"];
        assert_eq!(value["definitions"][0]["path"], TARGET);
        assert_eq!(value["definitions"][0]["line"], 1);
        assert_eq!(value["definitions"][0]["column"], 1);
        assert_eq!(
            value["definitions"][0]["endColumn"],
            TARGET_TEXT.lines().next().unwrap().len() + 1
        );
        assert_eq!(value["anchor"]["classification"], "usage");
        assert_eq!(value["semanticResolution"], false);
        assert!(!result.to_string().contains("body never returned"));

        let mut request = fixture(REFERENCES, false);
        let open = call(request.as_object().unwrap(), "fixture", &grant(), data).unwrap();
        let open = &open["structuredContent"];
        assert_eq!(open["callCount"], 2);
        assert_eq!(open["referenceCount"], 4);
        assert_eq!(open["items"][0]["column"], request["column"]);
        let terminal = fixture(REFERENCES, true);
        assert_eq!(open["items"][2]["column"], terminal["column"]);
        assert_eq!(open["items"][0]["classification"], "call");
        assert_eq!(open["items"][2]["classification"], "usage");
        assert_eq!(
            [
                &open["items"][0]["path"],
                &open["items"][1]["path"],
                &open["items"][2]["path"],
                &open["items"][3]["path"]
            ],
            [ROOT, VIEW, ROOT, VIEW]
        );
        request["maxResults"] = json!(1);
        let limited = call(request.as_object().unwrap(), "fixture", &grant(), data).unwrap();
        assert_eq!(
            limited["structuredContent"]["items"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(limited["structuredContent"]["truncated"], true);
    }

    #[test]
    fn definition_spaced_path_keeps_exact_anchors_and_reads_the_existing_grant_once() {
        let expected = call(
            fixture(DEFINITION, true).as_object().unwrap(),
            "fixture",
            &grant(),
            data,
        )
        .unwrap()["structuredContent"]["definitions"]
            .clone();
        for spelling in [
            "crate  :: pricing ::  quote",
            "crate\t::\tpricing:: \tquote",
        ] {
            let source = ROOT_TEXT.replace("crate::pricing::quote", spelling);
            let row = source.lines().nth(2).unwrap();
            for (token, classification) in [("crate", "call"), (SYMBOL, "usage")] {
                let byte = row.find(token).unwrap();
                let col = row[..byte].encode_utf16().count() + 1;
                let mut request = json!({"workspace":"fixture","action":DEFINITION,"symbol":SYMBOL,
                                         "path":ROOT,"line":3,"column":col});
                let mut seen = BTreeSet::new();
                let value = call(request.as_object().unwrap(), "fixture", &grant(), |p| {
                    assert!(seen.insert(p.to_owned()), "no second read for {p}");
                    if p == ROOT {
                        Some(source.as_bytes().to_vec())
                    } else {
                        data(p)
                    }
                })
                .unwrap();
                assert_eq!(seen, grant());
                assert_eq!(value["structuredContent"]["definitions"], expected);
                assert_eq!(
                    value["structuredContent"]["anchor"],
                    json!({"path":ROOT,"line":3,"column":col,"classification":classification})
                );
                assert!(!value.to_string().contains("body never returned"));
                request["action"] = json!(REFERENCES);
                let mut reference_reads = BTreeSet::new();
                let references = call(request.as_object().unwrap(), "fixture", &grant(), |p| {
                    assert!(
                        reference_reads.insert(p.to_owned()),
                        "no second read for {p}"
                    );
                    if p == ROOT {
                        Some(source.as_bytes().to_vec())
                    } else {
                        data(p)
                    }
                })
                .unwrap();
                assert_eq!(reference_reads, grant());
                let references = &references["structuredContent"];
                assert_eq!(references["definitions"], expected);
                assert_eq!(references["referenceCount"], 4);
                assert_eq!(
                    references["items"][if token == "crate" { 0 } else { 2 }]["column"],
                    col
                );
                request["maxResults"] = json!(1);
                let capped = call(request.as_object().unwrap(), "fixture", &grant(), |p| {
                    if p == ROOT {
                        Some(source.as_bytes().to_vec())
                    } else {
                        data(p)
                    }
                })
                .unwrap();
                assert_eq!(capped["structuredContent"]["truncated"], true);
                assert_eq!(
                    capped["structuredContent"]["items"]
                        .as_array()
                        .unwrap()
                        .len(),
                    1
                );
            }
            // The stricter declaration/trace observers are intentionally
            // unchanged. No exact qualified caller facts may be inferred here.
            for request in [
                json!({"workspace":"fixture","action":REFERENCES,"symbol":SYMBOL,
                       "path":TARGET,"line":1,"column":8}),
                json!({"workspace":"fixture","action":TRACE,"symbol":SYMBOL}),
            ] {
                assert_eq!(
                    call(request.as_object().unwrap(), "fixture", &grant(), |p| {
                        if p == ROOT {
                            Some(source.as_bytes().to_vec())
                        } else {
                            data(p)
                        }
                    }),
                    Err(REFUSED)
                );
            }
        }
        for rejected in [
            "crate /* blocked */ :: pricing::quote",
            "crate ::\n pricing::quote",
            "crate :: other::quote",
            "crate::pricing::quote::more",
        ] {
            assert!(!horizontal_qualified_path(rejected, "pricing", SYMBOL));
        }
    }

    #[test]
    fn rejects_module_redirection_wrong_position_unsupported_forms_and_ambiguity() {
        let request = fixture(DEFINITION, false);
        for (path, bad) in [
            (
                ROOT,
                "#[path=\"../anything.rs\"] mod pricing;\nmod view;\nfn root() { /* 🦀 */ crate::pricing::quote(); }\n",
            ),
            (
                ROOT,
                "mod pricing;\nmod view;\nfn root() { /* 🦀 */ view::pricing::quote(); }\n",
            ),
            (
                ROOT,
                "mod view;\nmod missing;\nfn root() { /* 🦀 */ crate::pricing::quote(); }\n",
            ),
            (
                ROOT,
                "mod pricing;\nmod view;\nfn root() { /* 🦀 */ crate::pricing::quote(); }\nfn quote() {}\n",
            ),
            (TARGET, "#[cfg(feature=\"anything\")] pub fn quote() {}\n"),
            (VIEW, "pub fn quote() {}\n"),
            (VIEW, "pub fn show() { include!(\"not-granted.rs\"); }\n"),
        ] {
            assert_eq!(
                call(request.as_object().unwrap(), "fixture", &grant(), |p| {
                    if p == path {
                        Some(bad.as_bytes().to_vec())
                    } else {
                        data(p)
                    }
                }),
                Err(REFUSED)
            );
        }
        let mut wrong = fixture(DEFINITION, false);
        wrong["path"] = json!("src/other.rs");
        assert_eq!(
            call(wrong.as_object().unwrap(), "fixture", &grant(), |_| panic!(
                "reject before reading"
            )),
            Err(REFUSED)
        );
        let mut wrong = fixture(DEFINITION, true);
        wrong["column"] = json!(wrong["column"].as_u64().unwrap() + 1);
        assert_eq!(
            call(wrong.as_object().unwrap(), "fixture", &grant(), data),
            Err(REFUSED)
        );
    }
}
