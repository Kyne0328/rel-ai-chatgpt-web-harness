//! Bounded Rust declaration syntax, shared with the optional fixture outline.
//! No project index, type checker, command, network, LSP or macro expansion.
//! Only the explicit preview feature includes raw fixture or graph outputs.
use proc_macro2::{Span, TokenStream, TokenTree};
use serde_json::{Value, json};
use std::collections::HashSet;
#[cfg(feature = "inspect-preview")]
use std::{collections::HashMap, ops::Range};
use syn::{
    spanned::Spanned,
    visit::{self, Visit},
};

#[cfg(feature = "inspect-preview")]
const LOGICAL_FILE: &str = "fixture.rs";
const MAX_SOURCE: usize = 16 * 1024;
#[cfg(feature = "inspect-preview")]
pub const MAX_FRAME: usize = 128 * 1024;
const MAX_TOKENS: usize = 1024;
const MAX_GROUPS: usize = 32;

struct Source<'a> {
    text: &'a str,
    line_starts: Vec<usize>,
}

impl<'a> Source<'a> {
    fn new(text: &'a str) -> Self {
        let mut line_starts = vec![0];
        line_starts.extend(
            text.bytes()
                .enumerate()
                .filter_map(|(i, b)| (b == b'\n').then_some(i + 1)),
        );
        Self { text, line_starts }
    }

    fn line(&self, offset: usize) -> usize {
        self.line_starts.partition_point(|start| *start <= offset)
    }

    fn position(&self, offset: usize) -> (usize, usize) {
        let offset = offset.min(self.text.len());
        let line = self.line(offset);
        let prefix = self
            .text
            .get(self.line_starts[line - 1]..offset)
            .unwrap_or("");
        (line, prefix.encode_utf16().count() + 1)
    }

    #[cfg(feature = "inspect-preview")]
    fn text(&self, range: Range<usize>) -> &'a str {
        self.text.get(range).unwrap_or("")
    }
}

#[derive(Clone)]
struct Symbol {
    name: String,
    qualified: String,
    kind: &'static str,
    start: usize,
    end: usize,
    name_offset: usize,
}

impl Symbol {
    fn as_value(&self, source: &Source<'_>) -> Value {
        let (start_line, start_column) = source.position(self.start);
        let (end_line, end_column) = source.position(self.end);
        let (name_line, name_column) = source.position(self.name_offset);
        json!({"name":self.name,"qualifiedName":self.qualified,"kind":self.kind,"startLine":start_line,
            "startColumn":start_column,"endLine":end_line,"endColumn":end_column,"nameLine":name_line,"nameColumn":name_column})
    }
}

#[cfg(feature = "inspect-preview")]
#[derive(Clone)]
struct UseBinding {
    specifier: String,
    imported: String,
    local: String,
}

#[cfg(feature = "inspect-preview")]
#[derive(Clone, Copy)]
enum CallForm {
    Identifier,
    Scoped,
    Other,
}

#[cfg(feature = "inspect-preview")]
struct Call {
    target: Range<usize>,
    syntax: CallForm,
    enclosing: Option<String>,
    declared_name: Option<String>,
}

#[cfg(feature = "inspect-preview")]
impl Call {
    fn as_value(&self, source: &Source<'_>, identifiers_only: bool) -> Option<Value> {
        let name = if identifiers_only {
            self.declared_name.as_deref()?
        } else {
            simple_identifier(source.text(self.target.clone()))?
        };
        let (line, column) = source.position(self.target.start);
        let (end_line, end_column) = source.position(self.target.end);
        Some(
            json!({"name":name,"role":"call","enclosingQualifiedName":self.enclosing,
            "line":line,"column":column,"endLine":end_line,"endColumn":end_column}),
        )
    }
}

#[derive(Default)]
struct Facts {
    scopes: Vec<String>,
    symbols: Vec<Symbol>,
    #[cfg(feature = "inspect-preview")]
    uses: Vec<(Option<UseBinding>, Option<String>)>,
    #[cfg(feature = "inspect-preview")]
    implementations: Vec<(String, String)>,
    #[cfg(feature = "inspect-preview")]
    calls: Vec<Call>,
}

fn simple_identifier(text: &str) -> Option<&str> {
    static IDENT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"[A-Za-z_$][A-Za-z0-9_$]*").expect("constant identifier match")
    });
    IDENT.find_iter(text).last().map(|matched| matched.as_str())
}
fn identifier_name(name: &syn::Ident) -> Option<String> {
    simple_identifier(&name.to_string()).map(str::to_owned)
}
#[cfg(feature = "inspect-preview")]
fn path_name(path: &syn::Path) -> Option<String> {
    identifier_name(&path.segments.last()?.ident)
}
#[cfg(feature = "inspect-preview")]
fn bound_simple_name(text: &str) -> &str {
    simple_identifier(text.split(['<', '[']).next().unwrap_or_default()).unwrap_or("")
}

fn visibility_start(vis: &syn::Visibility, fallback: Span) -> usize {
    if matches!(vis, syn::Visibility::Inherited) {
        fallback.byte_range().start
    } else {
        vis.span().byte_range().start
    }
}
fn modifier_start(defaultness: Option<syn::token::Default>, sig: &syn::Signature) -> Span {
    defaultness.map_or_else(|| sig.span(), |token| token.span)
}

#[derive(Clone, Copy)]
enum Projection {
    Granted,
    #[cfg(feature = "inspect-preview")]
    Fixture,
}

struct ReadAst<'a> {
    source: Source<'a>,
    facts: Facts,
    projection: Projection,
}

impl ReadAst<'_> {
    fn symbol(
        &mut self,
        name: &syn::Ident,
        kind: &'static str,
        start: usize,
        end: usize,
    ) -> Option<String> {
        let name_text = match self.projection {
            Projection::Granted => identifier_name(name)?,
            #[cfg(feature = "inspect-preview")]
            Projection::Fixture => {
                simple_identifier(self.source.text(name.span().byte_range()))?.to_owned()
            }
        };
        let qualified = self
            .facts
            .scopes
            .last()
            .map_or_else(|| name_text.clone(), |owner| format!("{owner}.{name_text}"));
        let name_offset = name.span().byte_range().start;
        self.facts.symbols.push(Symbol {
            name: name_text,
            qualified: qualified.clone(),
            kind,
            start,
            end,
            name_offset,
        });
        Some(qualified)
    }

    fn scope(&mut self, scope: Option<String>, visit: impl FnOnce(&mut Self)) {
        let scoped = scope.is_some();
        if let Some(scope) = scope {
            self.facts.scopes.push(scope);
        }
        visit(self);
        if scoped {
            self.facts.scopes.pop();
        }
    }

    #[cfg(feature = "inspect-preview")]
    fn call(&mut self, target: Range<usize>, syntax: CallForm, declared_name: Option<String>) {
        self.facts.calls.push(Call {
            target,
            syntax,
            enclosing: self.facts.scopes.last().cloned(),
            declared_name,
        });
    }
}

impl<'ast> Visit<'ast> for ReadAst<'_> {
    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        let start = visibility_start(
            &node.vis,
            modifier_start(node.modifiers.defaultness, &node.sig),
        );
        let scope = self.symbol(
            &node.sig.ident,
            "function",
            start,
            node.block.brace_token.span.close().byte_range().end,
        );
        self.scope(scope, |v| visit::visit_item_fn(v, node));
    }
    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        let start = visibility_start(
            &node.vis,
            modifier_start(node.modifiers.defaultness, &node.sig),
        );
        let scope = self.symbol(
            &node.sig.ident,
            "function",
            start,
            node.block.brace_token.span.close().byte_range().end,
        );
        self.scope(scope, |v| visit::visit_impl_item_fn(v, node));
    }
    fn visit_trait_item_fn(&mut self, node: &'ast syn::TraitItemFn) {
        if let Some(block) = &node.default {
            let scope = self.symbol(
                &node.sig.ident,
                "function",
                node.sig.span().byte_range().start,
                block.brace_token.span.close().byte_range().end,
            );
            self.scope(scope, |v| visit::visit_trait_item_fn(v, node));
        } else {
            visit::visit_trait_item_fn(self, node);
        }
    }
    fn visit_item_trait(&mut self, node: &'ast syn::ItemTrait) {
        let first = node
            .unsafety
            .map_or(node.trait_token.span, |token| token.span);
        let start = visibility_start(&node.vis, first);
        let scope = self.symbol(
            &node.ident,
            "trait",
            start,
            node.brace_token.span.close().byte_range().end,
        );
        self.scope(scope, |v| visit::visit_item_trait(v, node));
    }
    fn visit_item_struct(&mut self, node: &'ast syn::ItemStruct) {
        let start = visibility_start(&node.vis, node.struct_token.span);
        let end = node.span().byte_range().end;
        let scope = self.symbol(&node.ident, "struct", start, end);
        self.scope(scope, |v| visit::visit_item_struct(v, node));
    }
    fn visit_item_enum(&mut self, node: &'ast syn::ItemEnum) {
        self.symbol(
            &node.ident,
            "enum",
            visibility_start(&node.vis, node.enum_token.span),
            node.brace_token.span.close().byte_range().end,
        );
        visit::visit_item_enum(self, node);
    }
    fn visit_item_type(&mut self, node: &'ast syn::ItemType) {
        self.symbol(
            &node.ident,
            "type",
            visibility_start(&node.vis, node.type_token.span),
            node.semi_token.span.byte_range().end,
        );
        visit::visit_item_type(self, node);
    }
    fn visit_item_const(&mut self, node: &'ast syn::ItemConst) {
        self.symbol(
            &node.ident,
            "constant",
            visibility_start(&node.vis, node.const_token.span),
            node.semi_token.span.byte_range().end,
        );
        visit::visit_item_const(self, node);
    }
    fn visit_item_static(&mut self, node: &'ast syn::ItemStatic) {
        self.symbol(
            &node.ident,
            "variable",
            visibility_start(&node.vis, node.static_token.span),
            node.semi_token.span.byte_range().end,
        );
        visit::visit_item_static(self, node);
    }
    fn visit_impl_item_const(&mut self, node: &'ast syn::ImplItemConst) {
        let first = node
            .modifiers
            .defaultness
            .map_or(node.const_token.span, |token| token.span);
        self.symbol(
            &node.ident,
            "constant",
            visibility_start(&node.vis, first),
            node.semi_token.span.byte_range().end,
        );
        visit::visit_impl_item_const(self, node);
    }
    fn visit_impl_item_type(&mut self, node: &'ast syn::ImplItemType) {
        let first = node
            .modifiers
            .defaultness
            .map_or(node.type_token.span, |token| token.span);
        self.symbol(
            &node.ident,
            "type",
            visibility_start(&node.vis, first),
            node.semi_token.span.byte_range().end,
        );
        visit::visit_impl_item_type(self, node);
    }
    fn visit_trait_item_const(&mut self, node: &'ast syn::TraitItemConst) {
        self.symbol(
            &node.ident,
            "constant",
            node.const_token.span.byte_range().start,
            node.semi_token.span.byte_range().end,
        );
        visit::visit_trait_item_const(self, node);
    }
    fn visit_trait_item_type(&mut self, node: &'ast syn::TraitItemType) {
        if node.default.is_some() {
            self.symbol(
                &node.ident,
                "type",
                node.type_token.span.byte_range().start,
                node.semi_token.span.byte_range().end,
            );
        }
        visit::visit_trait_item_type(self, node);
    }

    #[cfg(feature = "inspect-preview")]
    fn visit_item_use(&mut self, node: &'ast syn::ItemUse) {
        let raw = self
            .source
            .text(node.use_token.span.byte_range().end..node.semi_token.span.byte_range().start)
            .trim();
        let binding = use_binding(&node.tree);
        let raw = (!matches!(self.projection, Projection::Granted)
            && matches!(node.vis, syn::Visibility::Inherited))
        .then(|| raw.to_owned());
        self.facts.uses.push((binding, raw));
    }

    #[cfg(feature = "inspect-preview")]
    fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
        if let Some((trait_path, _)) = &node.trait_ {
            let projection = if matches!(self.projection, Projection::Granted) {
                // Type macro tokens, const expressions and comments may
                // contain string data. Only AST path identifiers can leave.
                let implementing = match node.self_ty.as_ref() {
                    syn::Type::Path(path) if path.qself.is_none() => path_name(&path.path),
                    _ => None,
                };
                implementing.zip(path_name(trait_path))
            } else {
                let implementing =
                    bound_simple_name(self.source.text(node.self_ty.span().byte_range()))
                        .to_owned();
                let target = self
                    .source
                    .text(trait_path.span().byte_range())
                    .trim()
                    .to_owned();
                (!implementing.is_empty() && !target.is_empty()).then_some((implementing, target))
            };
            self.facts.implementations.extend(projection);
        }
        visit::visit_item_impl(self, node);
    }

    #[cfg(feature = "inspect-preview")]
    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        let syntax = if let syn::Expr::Path(path) = node.func.as_ref() {
            if path.qself.is_some()
                || path.path.leading_colon.is_some()
                || path
                    .path
                    .segments
                    .iter()
                    .any(|part| !part.arguments.is_empty())
            {
                CallForm::Other
            } else if path.path.segments.len() > 1 {
                CallForm::Scoped
            } else {
                CallForm::Identifier
            }
        } else {
            CallForm::Other
        };
        let name = if matches!(self.projection, Projection::Granted) {
            match node.func.as_ref() {
                syn::Expr::Path(path) => path_name(&path.path),
                syn::Expr::Field(field) => match &field.member {
                    syn::Member::Named(name) => identifier_name(name),
                    _ => None,
                },
                _ => None,
            }
        } else {
            None
        };
        self.call(node.func.span().byte_range(), syntax, name);
        visit::visit_expr_call(self, node);
    }

    #[cfg(feature = "inspect-preview")]
    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        let start = node.receiver.span().byte_range().start;
        let end = node.turbofish.as_ref().map_or_else(
            || node.method.span().byte_range().end,
            |types| types.span().byte_range().end,
        );
        let name = matches!(self.projection, Projection::Granted)
            .then(|| identifier_name(&node.method))
            .flatten();
        self.call(start..end, CallForm::Other, name);
        visit::visit_expr_method_call(self, node);
    }
}

#[cfg(feature = "inspect-preview")]
fn use_binding(tree: &syn::UseTree) -> Option<UseBinding> {
    let mut tree = tree;
    let mut parts = vec![];
    let (local, imported) = loop {
        match tree {
            syn::UseTree::Path(path) => {
                parts.push(path.ident.to_string());
                tree = &path.tree;
            }
            syn::UseTree::Name(name) => break (name.ident.to_string(), name.ident.to_string()),
            syn::UseTree::Rename(name) => break (name.rename.to_string(), name.ident.to_string()),
            syn::UseTree::Glob(_) | syn::UseTree::Group(_) => return None,
        }
    };
    let cut = parts
        .iter()
        .position(|part| !matches!(part.as_str(), "crate" | "super" | "self"))
        .unwrap_or(parts.len());
    let module = parts[cut..].join("/");
    if module.is_empty() && matches!(imported.as_str(), "crate" | "super" | "self") {
        return None;
    }
    let specifier = if module.is_empty() {
        imported.clone()
    } else {
        module
    };
    Some(UseBinding {
        specifier,
        local: simple_identifier(&local)?.to_owned(),
        imported: simple_identifier(&imported)?.to_owned(),
    })
}

#[cfg(feature = "inspect-preview")]
fn owner(facts: &Facts, source: &Source<'_>, offset: usize) -> Option<String> {
    // This deliberately projects the release resolver's row-range attribution,
    // not a full lexical binding, semantic scope, or type-checking guarantee.
    let line = source.line(offset);
    facts
        .symbols
        .iter()
        .filter_map(|symbol| {
            let start = source.line(symbol.start);
            let end = source.line(symbol.end);
            (start <= line && end >= line).then_some((end - start, &symbol.qualified))
        })
        .min_by_key(|(width, _)| *width)
        .map(|(_, name)| name.clone())
}

#[cfg(feature = "inspect-preview")]
#[derive(Hash, PartialEq, Eq)]
struct Relation {
    kind: &'static str,
    source: Option<String>,
    target: String,
    qualified: String,
    module: Option<String>,
}

#[cfg(feature = "inspect-preview")]
impl Relation {
    fn as_value(&self) -> Value {
        json!({"type":self.kind,"sourceQualifiedName":self.source,"sourceName":null,
            "targetName":self.target,"targetQualifiedName":self.qualified,"moduleSpecifier":self.module})
    }

    fn bound(
        kind: &'static str,
        source: Option<String>,
        raw: &str,
        bind: &HashMap<&str, &UseBinding>,
    ) -> Option<Self> {
        let name = bound_simple_name(raw);
        if name.is_empty() {
            return None;
        }
        let (target, module) = bind.get(name).map_or((name, None), |use_binding| {
            (
                use_binding.imported.as_str(),
                Some(use_binding.specifier.clone()),
            )
        });
        Some(Self {
            kind,
            source,
            target: target.into(),
            qualified: target.into(),
            module,
        })
    }
}

#[cfg(feature = "inspect-preview")]
fn ascii_identifier(name: &str) -> bool {
    name.as_bytes()
        .first()
        .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[cfg(feature = "inspect-preview")]
fn relation_values(facts: &Facts, source: &Source<'_>) -> Vec<Value> {
    let bindings: HashMap<&str, &UseBinding> = facts
        .uses
        .iter()
        .filter_map(|(binding, _)| {
            binding
                .as_ref()
                .map(|binding| (binding.local.as_str(), binding))
        })
        .collect();
    let mut constructors = vec![];
    let mut calls = vec![];
    for call in &facts.calls {
        let text = source.text(call.target.clone()).trim();
        match call.syntax {
            CallForm::Identifier if bindings.contains_key(text) => calls.extend(Relation::bound(
                "CALLS",
                owner(facts, source, call.target.start),
                text,
                &bindings,
            )),
            CallForm::Scoped => {
                let Some((prefix, method)) = text.split_once("::") else {
                    continue;
                };
                if !prefix
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_uppercase)
                    || !ascii_identifier(prefix)
                    || !ascii_identifier(method)
                {
                    continue;
                }
                let containing = owner(facts, source, call.target.start);
                if matches!(method, "new" | "default" | "from")
                    || method
                        .strip_prefix("with_")
                        .is_some_and(|suffix| !suffix.is_empty())
                {
                    constructors.extend(Relation::bound(
                        "USES_TYPE",
                        containing.clone(),
                        prefix,
                        &bindings,
                    ));
                }
                if let Some(binding) = bindings.get(prefix) {
                    calls.push(Relation {
                        kind: "CALLS",
                        source: containing,
                        target: method.into(),
                        qualified: format!("{}::{method}", binding.imported),
                        module: Some(binding.specifier.clone()),
                    });
                }
            }
            _ => (),
        }
    }
    let implementation = facts
        .implementations
        .iter()
        .filter_map(|(source, trait_name)| {
            Relation::bound("IMPLEMENTS", Some(source.clone()), trait_name, &bindings)
        });
    let mut seen = HashSet::new();
    implementation
        .chain(constructors)
        .chain(calls)
        .filter_map(|relation| {
            let value = relation.as_value();
            seen.insert(relation).then_some(value)
        })
        .collect()
}

#[cfg(feature = "inspect-preview")]
fn import_values(facts: &Facts) -> Vec<Value> {
    let structured = facts.uses.iter().filter_map(|(binding, _)| {
        binding
            .as_ref()
            .map(|binding| ("use", binding.specifier.as_str()))
    });
    let generic = facts.uses.iter().filter_map(|(_, raw)| {
        raw.as_deref()
            .filter(|s| !s.is_empty())
            .map(|statement| ("use_declaration", statement))
    });
    let mut seen = HashSet::new();
    structured
        .chain(generic)
        .filter(|item| seen.insert(*item))
        .map(|(kind, specifier)| json!({"kind":kind,"specifier":specifier}))
        .collect()
}

fn bounded_tokens(stream: &TokenStream) -> bool {
    let mut tokens = 0;
    let mut pending = vec![(0, stream.clone())];
    while let Some((depth, level)) = pending.pop() {
        if depth > MAX_GROUPS {
            return false;
        }
        for token in level {
            tokens += 1;
            if tokens > MAX_TOKENS {
                return false;
            }
            if let TokenTree::Group(group) = token {
                pending.push((depth + 1, group.stream()));
            }
        }
    }
    true
}

/// Projects declared Rust symbols, syntactic calls, use metadata, and the
/// pinned release's narrow static trait/constructor/import-call relationships.
/// It does not infer framework routes, cross-file resolution, or references.
#[cfg(feature = "inspect-preview")]
pub fn preview(input: &Value) -> Result<Value, &'static str> {
    let source = input
        .as_object()
        .filter(|fields| fields.len() == 1)
        .and_then(|fields| fields.get("source"))
        .and_then(Value::as_str)
        .ok_or("Expected only a bounded Rust fixture source string.")?;
    outline(source, Projection::Fixture)
}

#[cfg(feature = "inspect-preview")]
pub(crate) fn granted_outline(source: &str) -> Result<Value, &'static str> {
    outline(source, Projection::Granted)
}

#[cfg(all(
    target_os = "linux",
    any(feature = "inspect-preview", feature = "released-rust-symbol")
))]
pub(crate) fn granted_declarations(source: &str) -> Result<Vec<Value>, &'static str> {
    let reader = bounded_ast(source, Projection::Granted)?;
    Ok(declaration_values(&reader))
}

// Keep this AST helper private to the crate, never to a public tool or an
// executor result. A canonical caller must stay inside its owned parse scope.
pub(crate) fn bounded_file(source: &str) -> Result<syn::File, &'static str> {
    if source.len() > MAX_SOURCE || source.contains('\0') {
        return Err("Expected only a bounded Rust fixture source string.");
    }
    let syntax_failure = "Rust fixture syntax could not be parsed; no partial facts were returned.";
    // A conservative cheap cap before tokenization also bounds extremely
    // deep malformed input. It may count open delimiters inside literals.
    if source
        .bytes()
        .filter(|b| matches!(b, b'(' | b'[' | b'{'))
        .take(257)
        .count()
        > 256
    {
        return Err("Rust fixture exceeds the token or nesting budget.");
    }
    let tokens = source.parse::<TokenStream>().map_err(|_| syntax_failure)?;
    if !bounded_tokens(&tokens) {
        return Err("Rust fixture exceeds the token or nesting budget.");
    }
    syn::parse2::<syn::File>(tokens).map_err(|_| syntax_failure)
}

fn bounded_ast(source: &str, projection: Projection) -> Result<ReadAst<'_>, &'static str> {
    let file = bounded_file(source)?;
    let mut reader = ReadAst {
        source: Source::new(source),
        facts: Facts::default(),
        projection,
    };
    reader.visit_file(&file);
    Ok(reader)
}

fn declaration_values(reader: &ReadAst<'_>) -> Vec<Value> {
    let mut seen = HashSet::new();
    reader
        .facts
        .symbols
        .iter()
        .filter(|symbol| seen.insert((&symbol.qualified, symbol.start)))
        .map(|symbol| symbol.as_value(&reader.source))
        .collect()
}

#[cfg(feature = "inspect-preview")]
fn outline(source: &str, projection: Projection) -> Result<Value, &'static str> {
    let reader = bounded_ast(source, projection)?;
    let facts = &reader.facts;
    let symbols = declaration_values(&reader);
    let identifiers_only = matches!(projection, Projection::Granted);
    let mut seen_calls = HashSet::new();
    let calls: Vec<_> = facts
        .calls
        .iter()
        .filter_map(|call| call.as_value(&reader.source, identifiers_only))
        .filter(|dto| {
            seen_calls.insert((
                dto["name"].as_str().unwrap_or_default().to_owned(),
                dto["line"].as_u64().unwrap_or_default(),
                dto["column"].as_u64().unwrap_or_default(),
            ))
        })
        .collect();
    Ok(
        json!({"ok":true,"path":LOGICAL_FILE,"language":"rust","parser":"syn","parseError":false,
        "scope":"syntheticFile","resolvedAcrossFiles":false,"symbols":symbols,
        "calls":calls,"imports":import_values(facts),"relations":relation_values(facts,&reader.source)}),
    )
}

#[cfg(all(test, feature = "inspect-preview"))]
mod tests {
    use super::*;

    #[test]
    fn refused_parse_cannot_leak_partial_symbols() {
        let malformed = json!({"source":"fn safe() {}\nfn broken("});
        assert!(preview(&malformed).is_err());
        let depth = format!(
            "fn nesting() {{ let x = {}0{}; }}",
            "(".repeat(40),
            ")".repeat(40)
        );
        assert!(
            preview(&json!({"source":depth}))
                .unwrap_err()
                .contains("budget")
        );
        assert!(preview(&json!({"source":"fn fixture() {}","path":"/tmp/anything"})).is_err());
        assert!(preview(&json!({"source":"\0"})).is_err());
    }
}
