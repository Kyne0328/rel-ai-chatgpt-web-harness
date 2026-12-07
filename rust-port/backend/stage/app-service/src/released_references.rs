//! Canonical 1.3.0 structural occurrence subset, for one existing exact Rust
//! file grant only. This is not semantic navigation, a project index, or a tool
//! entry point. The caller must supply the central ordinary-path predicate and
//! the same stable, bounded descriptor reader used by canonical symbol.
use crate::{
    inspect_syntax::bounded_file,
    released_symbol::{self, MAX_FILE_BYTES, inspect_owned_parse},
};
use proc_macro2::{Ident, Span};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, io};
use syn::{
    BinOp, Expr, Item, ItemFn, Lit, Pat, ReturnType, Safety, Stmt, Type, Visibility,
    spanned::Spanned,
};

pub(crate) const IMPLEMENTATION: &str = "implementation";
const IMPLEMENTATION_REFUSED: &str = "Structural implementation unavailable. Select the trait name in a supported same-file impl for an eligible declared struct.";
pub(crate) const ACTION: &str = "references";
const MAX_RESULTS: usize = 1_000;
const DEFAULT_MAX_RESULTS: usize = 200;
const MAX_SYMBOL_BYTES: usize = 128;
const MAX_EXPR_NODES: usize = 256;
const MAX_EXPR_DEPTH: usize = 24;
const REFUSED: &str = "Structural references unavailable. An exact ordinary Rust file grant, a unique simple function, and supported bare name syntax are required.";

pub(crate) fn augment_tool(mut tool: Value) -> Value {
    tool["description"] = json!(
        "Inspect one explicitly granted Rust file. symbol locates a unique top-level function, struct, enum, or plain scalar type alias by name (maxResults 1–1000); alias lookup does not resolve types or imports. references locates bare syntactic call/usage positions for a unique simple function (maxResults 1–1000, default 200) only if the entire file has supported simple function syntax. Plain parentheses can group an otherwise supported expression; they do not make parenthesized callees or other compound forms eligible. Counts apply only to that file. Unavailable is not zero references. No source excerpts, binding resolution, index, other files, language server, compiler, or command."
    );
    let schema = &mut tool["inputSchema"];
    schema["properties"]["action"] = json!({
        "type":"string", "enum":["symbol", ACTION],
        "description":"symbol: top-level declaration; references: single-file syntactic positions, not resolved references."
    });
    // Keep the flat schema shape that 1.3.0 discovery clients can import.
    schema["properties"]["maxResults"]["description"] = json!(
        "Range 1–1000 for both actions. Omitted references cap: 200. Fractional references limits round down."
    );
    tool
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Role {
    Call,
    Usage,
}

impl Role {
    fn label(self) -> &'static str {
        match self {
            Self::Call => "call",
            Self::Usage => "usage",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Point {
    line: usize,
    column: usize,
}

struct Location {
    role: Role,
    point: Point,
}

struct Source<'a> {
    text: &'a str,
    starts: Vec<usize>,
}

impl<'a> Source<'a> {
    fn new(text: &'a str) -> Self {
        let starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(offset, _)| offset + 1))
            .collect();
        Self { text, starts }
    }

    fn point(&self, offset: usize) -> Option<Point> {
        let line = self.starts.partition_point(|start| *start <= offset);
        let prefix = self.text.get(self.starts[line - 1]..offset)?;
        Some(Point {
            line,
            column: prefix.encode_utf16().count() + 1,
        })
    }

    fn ident_offset(&self, ident: &Ident) -> Option<usize> {
        let bytes = ident.span().byte_range();
        (*ident == self.text.get(bytes.clone())?).then_some(bytes.start)
    }
}

fn plain_name(name: &str) -> bool {
    name.len() <= MAX_SYMBOL_BYTES
        && name
            .as_bytes()
            .first()
            .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        && !matches!(name, "_" | "self" | "Self" | "super" | "crate")
}

// The bounded ASCII request identifier is checked without starting the
// parser or touching its TLS on the dispatcher, before the one scoped read.
// Non-identifiers match pinned Syn's reserved plain spelling table; raw
// spellings never pass plain_name. The parsed file still has to prove a match.
fn plain_query(name: &str) -> bool {
    plain_name(name)
        && !primitive(name)
        && !matches!(
            name,
            "abstract"
                | "as"
                | "async"
                | "await"
                | "become"
                | "box"
                | "break"
                | "const"
                | "continue"
                | "do"
                | "dyn"
                | "else"
                | "enum"
                | "extern"
                | "false"
                | "final"
                | "fn"
                | "for"
                | "if"
                | "impl"
                | "in"
                | "let"
                | "loop"
                | "macro"
                | "match"
                | "mod"
                | "move"
                | "mut"
                | "override"
                | "priv"
                | "pub"
                | "ref"
                | "return"
                | "static"
                | "str"
                | "struct"
                | "trait"
                | "true"
                | "try"
                | "type"
                | "typeof"
                | "unsafe"
                | "unsized"
                | "use"
                | "virtual"
                | "where"
                | "while"
                | "yield"
        )
}

fn simple_ident(path: &syn::Path) -> Option<&Ident> {
    if path.leading_colon.is_some() || path.segments.len() != 1 {
        return None;
    }
    let segment = path.segments.first()?;
    (segment.arguments.is_empty() && plain_name(&segment.ident.to_string()))
        .then_some(&segment.ident)
}

fn primitive(name: &str) -> bool {
    matches!(
        name,
        "u8" | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "f32"
            | "f64"
            | "bool"
            | "char"
    )
}

fn simple_type_ident(ty: &Type) -> Option<&Ident> {
    let Type::Path(ty) = ty else { return None };
    if !ty.attrs.is_empty() || ty.qself.is_some() {
        return None;
    }
    simple_ident(&ty.path)
}

// Return only already-admitted grammar facts, never stringified source.
fn declared_return(output: &ReturnType, symbol: &str) -> Option<Option<String>> {
    let ReturnType::Type(_, ty) = output else {
        return Some(None);
    };
    let rendered = match ty.as_ref() {
        Type::Path(_) => simple_type_ident(ty)
            .filter(|found| *found != symbol)
            .map(Ident::to_string)
            .filter(|name| primitive(name))?,
        Type::Tuple(unit) if unit.attrs.is_empty() && unit.elems.is_empty() => "()".into(),
        Type::Reference(reference)
            if reference.attrs.is_empty()
                && reference.mutability.is_none()
                && reference
                    .lifetime
                    .as_ref()
                    .is_some_and(|lifetime| lifetime.ident == "static")
                && !matches!(symbol, "static" | "str")
                && simple_type_ident(&reference.elem).is_some_and(|found| found == "str") =>
        {
            "&'static str".into()
        }
        _ => return None,
    };
    Some(Some(rendered))
}

fn file_dialect(source: &str) -> bool {
    !source.starts_with("#!")
        && !source.chars().any(|c| {
            c == '\u{feff}'
                || ((c.is_whitespace() || c.is_control()) && !matches!(c, ' ' | '\t' | '\r' | '\n'))
        })
        && source
            .match_indices('\r')
            .all(|(offset, _)| source.as_bytes().get(offset + 1) == Some(&b'\n'))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ObservationMode {
    References,
    LocalReferences,
    Anchor,
    LocalDefinition,
    LocalHover,
    Trace,
    LocalTrace,
}

// The one-parameter navigation subset checks written syntax only.
#[derive(Clone, Copy)]
enum SelectedParameter {
    Integer(&'static str),
    Bool,
}

fn scalar_parameter(function: &ItemFn) -> Option<SelectedParameter> {
    let inputs = &function.sig.inputs;
    let Some(syn::FnArg::Typed(argument)) = inputs.first() else {
        return None;
    };
    let Pat::Ident(name) = argument.pat.as_ref() else {
        return None;
    };
    if inputs.len() != 1
        || !argument.attrs.is_empty()
        || !name.attrs.is_empty()
        || name.by_ref.is_some()
        || name.mutability.is_some()
        || name.subpat.is_some()
        || !plain_query(&name.ident.to_string())
        || name.ident == function.sig.ident
        || name.ident == "gen"
    {
        return None;
    }
    let scalar = simple_type_ident(&argument.ty)?.to_string();
    if scalar == "bool" {
        Some(SelectedParameter::Bool)
    } else {
        const INTEGERS: [&str; 12] = [
            "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize",
        ];
        INTEGERS.into_iter().find(|name| *name == scalar).map(SelectedParameter::Integer)
    }
}

// Admit one literal local receiver for a bare function value. Record the
// argument's own name token, not an inferred call through the receiver.
fn literal_callback_receiver(function: &ItemFn, source: &str, selected: &str) -> Option<String> {
    let sig = &function.sig;
    let helper = sig.ident.to_string();
    let syn::FnArg::Typed(parameter) = sig.inputs.first()? else {
        return None;
    };
    let Pat::Ident(binding) = parameter.pat.as_ref() else {
        return None;
    };
    let variable = binding.ident.to_string();
    if !matches!(function.vis, Visibility::Inherited)
        || !plain_query(&helper)
        || !plain_query(&variable)
        || helper == selected
        || variable == selected
        || variable == helper
        || helper == "gen"
        || variable == "gen"
        || source.get(sig.span().byte_range())? != format!("fn {helper}({variable}: fn())")
    {
        return None;
    }
    let [Stmt::Expr(Expr::Call(call), _)] = function.block.stmts.as_slice() else {
        return None;
    };
    let Expr::Path(callee) = call.func.as_ref() else {
        return None;
    };
    (call.attrs.is_empty()
        && call.args.is_empty()
        && callee.attrs.is_empty()
        && callee.qself.is_none()
        && simple_ident(&callee.path).is_some_and(|name| name == &variable))
        .then_some(helper)
}

// Admit one plainly spelled local enum dispatcher, not general pattern or
// name resolution. Every arm must select a distinct explicitly listed unit variant.
struct EnumDispatch {
    enum_name: String,
    function: String,
    input: String,
    variants: BTreeSet<String>,
}

fn enum_dispatch(file: &syn::File, source: &str, selected: &str) -> Option<EnumDispatch> {
    let mut declarations = file.items.iter().filter_map(|item| match item {
        Item::Enum(item) => Some(item),
        _ => None,
    });
    let item = declarations.next()?;
    let enum_name = item.ident.to_string();
    if declarations.next().is_some()
        || !item.attrs.is_empty()
        || !plain_query(&enum_name)
        || enum_name == selected
        || item.variants.len() < 2
        || !unit_variant_enum(item, source.get(item.span().byte_range())?, &["", "pub ", "pub(crate) "])
    {
        return None;
    }
    let mut dispatchers = file.items.iter().filter_map(|item| {
        let Item::Fn(function) = item else { return None };
        let name = function.sig.ident.to_string();
        if name == selected || name == enum_name || function.sig.inputs.len() != 1
            || !matches!(function.block.stmts.as_slice(), [Stmt::Expr(Expr::Match(_), _)])
        {
            return None;
        }
        let syn::FnArg::Typed(arg) = function.sig.inputs.first()? else { return None };
        let Pat::Ident(bind) = arg.pat.as_ref() else { return None };
        let input = bind.ident.to_string();
        (plain_query(&input)
            && input != selected
            && input != name
            && input != enum_name
            && source.get(arg.span().byte_range())? == format!("{input}: {enum_name}"))
            .then_some((name, input))
    });
    let (function, input) = dispatchers.next()?;
    if dispatchers.next().is_some() {
        return None;
    }
    Some(EnumDispatch {
        enum_name,
        function,
        input,
        variants: item.variants.iter().map(|v| v.ident.to_string()).collect(),
    })
}

struct Inspect<'a> {
    source: Source<'a>,
    symbol: &'a str,
    mode: ObservationMode,
    selected_parameter: Option<SelectedParameter>,
    callback_receiver: Option<String>,
    selected_unit_value: bool,
    saw_qualified: bool,
    items: Vec<Location>,
    remaining: usize,
}

impl Inspect<'_> {
    fn hit(&mut self, ident: &Ident, role: Role) -> Option<()> {
        if !plain_name(&ident.to_string()) {
            return None;
        }
        let offset = self.source.ident_offset(ident)?;
        if ident == self.symbol {
            self.items.push(Location {
                role,
                point: self.source.point(offset)?,
            });
        }
        Some(())
    }

    // In ordinary single-file navigation, `self::name` spells
    // the current module, not another hierarchy to inspect. Admit only the
    // exact selected terminal token; reject every other qualified spelling.
    fn current_module_terminal<'p>(&self, path: &'p syn::Path) -> Option<&'p Ident> {
        if !matches!(self.mode, ObservationMode::LocalDefinition | ObservationMode::LocalHover | ObservationMode::LocalReferences)
            || (self.selected_parameter.is_some() && self.mode != ObservationMode::LocalDefinition)
            || path.leading_colon.is_some()
            || path.segments.len() != 2
        {
            return None;
        }
        let first = path.segments.first()?;
        let last = path.segments.last()?;
        if first.ident != "self"
            || !first.arguments.is_empty()
            || last.ident != self.symbol
            || !last.arguments.is_empty()
            || self
                .source
                .text
                .get(path.span().byte_range())?
                .strip_prefix("self::")?
                != self.symbol
        {
            return None;
        }
        Some(&last.ident)
    }

    fn hit_path(&mut self, path: &syn::Path, role: Role) -> Option<()> {
        if let Some(ident) = simple_ident(path) {
            return self.hit(ident, role);
        }
        let terminal = self.current_module_terminal(path)?;
        self.saw_qualified = true;
        if self.mode == ObservationMode::LocalReferences && role == Role::Call {
            // Tagged structural References records both the call across the
            // qualified token and the separately visited terminal identifier.
            self.items.push(Location {
                role: Role::Call,
                point: self.source.point(path.span().byte_range().start)?,
            });
            self.hit(terminal, Role::Usage)
        } else {
            self.hit(terminal, role)
        }
    }

    fn guard_condition(&mut self, condition: &Expr, depth: usize) -> Option<()> {
        // This is a syntactic scan, not an inference about condition truth.
        match condition {
            Expr::Lit(literal) if matches!(literal.lit, Lit::Bool(_)) => {}
            Expr::Call(call)
                if call.args.is_empty()
                    && matches!(call.func.as_ref(), Expr::Path(p)
                        if p.qself.is_none() && simple_ident(&p.path).is_some()) => {}
            _ => return None,
        }
        self.expression(condition, depth)
    }

    fn return_value(&mut self, returned: &syn::ExprReturn, depth: usize) -> Option<()> {
        if !returned.attrs.is_empty() || depth >= MAX_EXPR_DEPTH {
            return None;
        }
        self.remaining = self.remaining.checked_sub(1)?;
        self.expression(returned.expr.as_ref()?, depth + 1)
    }

    fn expression(&mut self, expr: &Expr, depth: usize) -> Option<()> {
        self.remaining = self.remaining.checked_sub(1)?;
        if depth > MAX_EXPR_DEPTH {
            return None;
        }
        match expr {
            // Keep the inner token's own source span and charge both the
            // wrapper and inner expression to the existing depth/node limits.
            // This does not change the separate bare-callee check below.
            Expr::Paren(group)
                if matches!(self.mode, ObservationMode::References | ObservationMode::LocalReferences)
                    && group.attrs.is_empty() =>
            {
                self.expression(&group.expr, depth + 1)?;
            }
            Expr::Path(bare) if bare.attrs.is_empty() && bare.qself.is_none() => {
                self.hit_path(&bare.path, Role::Usage)?;
            }
            Expr::Call(call) if call.attrs.is_empty() => {
                let Expr::Path(bare) = call.func.as_ref() else {
                    return None;
                };
                if !bare.attrs.is_empty() || bare.qself.is_some() {
                    return None;
                }
                let parameter = if simple_ident(&bare.path).is_some_and(|ident| ident == self.symbol)
                    || (self.mode == ObservationMode::LocalDefinition
                        && self.current_module_terminal(&bare.path).is_some())
                {
                    self.selected_parameter
                } else {
                    None
                };
                let callback_receiver = self.callback_receiver.as_deref().is_some_and(|receiver| {
                    simple_ident(&bare.path).is_some_and(|name| name == receiver)
                });
                match (parameter, call.args.first(), call.args.len()) {
                    (None, None, 0) if !callback_receiver => {}
                    (Some(parameter), Some(arg @ Expr::Lit(literal)), 1)
                        if matches!(
                            (parameter, &literal.lit),
                            (SelectedParameter::Integer(_), Lit::Int(_))
                                | (SelectedParameter::Bool, Lit::Bool(_))
                        ) =>
                    {
                        self.expression(arg, depth + 1)?;
                    }
                    (None, Some(arg @ Expr::Path(value)), 1)
                        if callback_receiver
                            && value.attrs.is_empty()
                            && value.qself.is_none()
                            && simple_ident(&value.path).is_some_and(|name| name == self.symbol) =>
                    {
                        self.expression(arg, depth + 1)?;
                    }
                    _ => return None,
                }
                self.hit_path(&bare.path, Role::Call)?;
            }
            Expr::Reference(reference)
                if matches!(self.mode, ObservationMode::LocalDefinition | ObservationMode::LocalReferences)
                    && reference.attrs.is_empty()
                    && reference.mutability.is_none() =>
            {
                // An immutable borrow adds no binding or call by itself. Only
                // reuse the exact selected bare name or direct-call token.
                let operand = reference.expr.as_ref();
                let path = match operand {
                    Expr::Path(path) => path,
                    Expr::Call(call) => {
                        let Expr::Path(path) = call.func.as_ref() else {
                            return None;
                        };
                        path
                    }
                    _ => return None,
                };
                if path.qself.is_some()
                    || !path.attrs.is_empty()
                    || !simple_ident(&path.path).is_some_and(|name| name == self.symbol)
                {
                    return None;
                }
                self.expression(operand, depth + 1)?;
            }
            // Trace observes each written call site once, regardless of whether
            // a loop ever executes. Do not resolve predicates or follow flow.
            Expr::While(loop_expr) if self.mode == ObservationMode::LocalTrace
                && self.selected_parameter.is_none()
                && loop_expr.attrs.is_empty()
                && loop_expr.label.is_none() =>
            {
                let is_plain_call = |expr: &Expr| matches!(expr, Expr::Call(call)
                    if call.attrs.is_empty() && call.args.is_empty()
                        && matches!(call.func.as_ref(), Expr::Path(p) if p.attrs.is_empty()
                            && p.qself.is_none() && simple_ident(&p.path).is_some()));
                if !is_plain_call(&loop_expr.cond)
                    || !(1..=4).contains(&loop_expr.body.stmts.len())
                {
                    return None;
                }
                self.expression(&loop_expr.cond, depth + 1)?;
                for stmt in &loop_expr.body.stmts {
                    let Stmt::Expr(expr, Some(_)) = stmt else { return None };
                    if !is_plain_call(expr) {
                        return None;
                    }
                    self.expression(expr, depth + 1)?;
                }
            }
            Expr::If(branch)
                if matches!(self.mode, ObservationMode::LocalDefinition | ObservationMode::LocalReferences)
                    && branch.attrs.is_empty() =>
            {
                // Observe both arms, irrespective of the condition. Admission
                // recognizes only a written bool or a direct bare zero-arg call.
                let (_, otherwise) = branch.else_branch.as_ref()?;
                let Expr::Block(otherwise) = otherwise.as_ref() else {
                    return None;
                };
                if !otherwise.attrs.is_empty() || otherwise.label.is_some() {
                    return None;
                }
                let [Stmt::Expr(yes, _)] = branch.then_branch.stmts.as_slice() else {
                    return None;
                };
                let [Stmt::Expr(no, _)] = otherwise.block.stmts.as_slice() else {
                    return None;
                };
                self.guard_condition(&branch.cond, depth + 1)?;
                self.expression(yes, depth + 1)?;
                self.expression(no, depth + 1)?;
            }
            Expr::Binary(binary)
                if binary.attrs.is_empty()
                    && matches!(binary.op, BinOp::Add(_) | BinOp::Sub(_) | BinOp::Mul(_)) =>
            {
                self.expression(&binary.left, depth + 1)?;
                self.expression(&binary.right, depth + 1)?;
            }
            Expr::Lit(lit) if lit.attrs.is_empty() => match &lit.lit {
                Lit::Int(value)
                    if value.suffix().is_empty()
                        && value
                            .to_string()
                            .bytes()
                            .all(|b| b.is_ascii_digit() || b == b'_') => {}
                Lit::Bool(_) => {}
                Lit::Str(value) if value.suffix().is_empty() => {}
                _ => return None,
            },
            _ => return None,
        }
        Some(())
    }

    fn dispatch_body(&mut self, item: &ItemFn, dispatch: &EnumDispatch) -> Option<()> {
        let [Stmt::Expr(Expr::Match(branches), _)] = item.block.stmts.as_slice() else { return None };
        let Expr::Path(input) = branches.expr.as_ref() else { return None };
        if !branches.attrs.is_empty()
            || !input.attrs.is_empty()
            || input.qself.is_some()
            || !simple_ident(&input.path).is_some_and(|name| name == &dispatch.input)
            || branches.arms.len() != dispatch.variants.len()
        {
            return None;
        }
        self.remaining = self.remaining.checked_sub(2)?;
        let mut seen = BTreeSet::new();
        for arm in &branches.arms {
            // Pinned Syn represents guard syntax as Pat::Guard, not Pat::Path.
            let Pat::Path(pattern) = &arm.pat else { return None };
            let path = self.source.text.get(pattern.path.span().byte_range())?;
            let (owner, variant) = path.split_once("::")?;
            if !arm.attrs.is_empty()
                || !pattern.attrs.is_empty()
                || pattern.qself.is_some()
                || owner != dispatch.enum_name
                || !dispatch.variants.contains(variant)
                || !seen.insert(variant)
            {
                return None;
            }
            self.remaining = self.remaining.checked_sub(1)?;
            let expression = match arm.body.as_ref() {
                Expr::Block(block) if block.attrs.is_empty() && block.label.is_none() =>
                    match block.block.stmts.as_slice() {
                        [Stmt::Expr(expression, _)] => expression,
                        _ => return None,
                    },
                other => other,
            };
            self.expression(expression, 1)?;
        }
        Some(())
    }

    fn body(&mut self, item: &ItemFn) -> Option<()> {
        let statements = &item.block.stmts;
        let local_navigation = matches!(self.mode, ObservationMode::LocalDefinition | ObservationMode::LocalReferences);
        for (index, statement) in statements.iter().enumerate() {
            match statement {
                Stmt::Expr(Expr::Return(returned), _)
                    if local_navigation && index + 1 == statements.len() =>
                {
                    self.return_value(returned, 0)?;
                }
                Stmt::Expr(Expr::If(branch), _)
                    if local_navigation
                        && branch.attrs.is_empty()
                        && branch.else_branch.is_none()
                        && index + 2 == statements.len()
                        && matches!(statements.last(), Some(Stmt::Expr(_, _))) =>
                {
                    // Admit a single explicit guard return with one written
                    // final fallback. Scan both; do not follow control flow.
                    let [Stmt::Expr(Expr::Return(returned), _)] = branch.then_branch.stmts.as_slice() else {
                        return None;
                    };
                    self.remaining = self.remaining.checked_sub(1)?;
                    self.guard_condition(&branch.cond, 1)?;
                    self.return_value(returned, 1)?;
                }
                Stmt::Expr(expr, _) => self.expression(expr, 0)?,
                Stmt::Local(local)
                    if local.attrs.is_empty() && local.modifiers.require_empty().is_ok() =>
                {
                    let (binding, annotation) = match &local.pat {
                        Pat::Ident(binding) => (binding, None),
                        Pat::Type(typed) if local_navigation && typed.attrs.is_empty() => {
                            let Pat::Ident(binding) = typed.pat.as_ref() else { return None };
                            let pointer = matches!(typed.ty.as_ref(), Type::FnPtr(_))
                                && self.source.text.get(typed.ty.span().byte_range())? == "fn()";
                            if !pointer
                                && !simple_type_ident(&typed.ty).is_some_and(|ty| primitive(&ty.to_string()))
                            {
                                return None;
                            }
                            (binding, Some(pointer))
                        }
                        _ => return None,
                    };
                    if !binding.attrs.is_empty()
                        || binding.by_ref.is_some()
                        || binding.mutability.is_some()
                        || binding.subpat.is_some()
                        || !plain_name(&binding.ident.to_string())
                        || binding.ident == self.symbol
                        || self.callback_receiver.as_deref().is_some_and(|name| binding.ident == name)
                    {
                        return None;
                    }
                    self.source.ident_offset(&binding.ident)?;
                    let initializer = local.init.as_ref()?;
                    if initializer.diverge.is_some() {
                        return None;
                    }
                    if annotation == Some(true) {
                        let Expr::Path(value) = initializer.expr.as_ref() else { return None };
                        if !self.selected_unit_value
                            || !value.attrs.is_empty()
                            || value.qself.is_some()
                            || !simple_ident(&value.path).is_some_and(|name| name == self.symbol)
                        {
                            return None;
                        }
                    } else if annotation == Some(false)
                        && !matches!(
                            initializer.expr.as_ref(),
                            Expr::Call(_) | Expr::Binary(_) | Expr::If(_) | Expr::Lit(_)
                        )
                    {
                        // A bare function value is not an admitted scalar
                        // initializer. Do not reinterpret it as a call.
                        return None;
                    }
                    // Follow the written initializer only; a later local
                    // pointer call never counts as a call to the selected function.
                    self.expression(&initializer.expr, 0)?;
                }
                _ => return None,
            }
        }
        Some(())
    }

    fn span_points(&self, start: Span, end: Span) -> Option<(Point, Point)> {
        let start_offset = start.byte_range().start;
        let end_offset = end.byte_range().end;
        if start_offset >= end_offset {
            return None;
        }
        Some((
            self.source.point(start_offset)?,
            self.source.point(end_offset)?,
        ))
    }
}

#[derive(Clone, Copy)]
enum DeclarationVisibility {
    Private,
    Public,
    Crate,
}

impl DeclarationVisibility {
    fn spelling(self) -> &'static str {
        match self {
            Self::Private => "",
            Self::Public => "pub ",
            Self::Crate => "pub(crate) ",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Private => "private",
            Self::Public => "public",
            Self::Crate => "crate",
        }
    }
}

struct Declaration {
    start: Point,
    end: Point,
    visibility: DeclarationVisibility,
    explicit_return: Option<String>,
    parameter: Option<SelectedParameter>,
}

impl Declaration {
    fn structural_signature(&self, name: &str) -> String {
        let visibility = self.visibility.spelling();
        let suffix = self
            .explicit_return
            .as_ref()
            .map_or_else(String::new, |ty| format!(" -> {ty}"));
        // Canonical placeholder: never include the written argument binding.
        let parameter = match self.parameter {
            Some(SelectedParameter::Integer(scalar)) => format!("_: {scalar}"),
            Some(SelectedParameter::Bool) => "_: bool".to_owned(),
            None => String::new(),
        };
        format!("{visibility}fn {name}({parameter}){suffix}")
    }
}

struct TracePeer {
    name: String,
    start: Point,
    end: Point,
}

struct InspectedFile {
    declaration: Declaration,
    saw_qualified: bool,
    locations: Vec<Location>,
    trace_peers: Vec<TracePeer>,
}

fn plain_decimal_u8(spelling: &str) -> bool {
    spelling.len() <= 3 && spelling.parse::<u8>().is_ok_and(|n| n.to_string() == spelling)
}

// A single inert literal constant can share the known file; it is not the
// selected definition and neither its value nor any binding is reported.
fn literal_companion_const(item: &syn::ItemConst, source: &str) -> Option<String> {
    let name = item.ident.to_string();
    if !item.attrs.is_empty()
        || !plain_query(&name)
        || name == "gen"
        || item.generics.lt_token.is_some()
        || !item.generics.params.is_empty()
        || item.generics.where_clause.is_some()
    {
        return None;
    }
    let ty = simple_type_ident(&item.ty)?.to_string();
    let Expr::Lit(literal) = item.expr.as_ref() else {
        return None;
    };
    if !literal.attrs.is_empty() {
        return None;
    }
    let value = source.get(literal.span().byte_range())?;
    match (ty.as_str(), &literal.lit) {
        ("bool", Lit::Bool(_)) if matches!(value, "true" | "false") => {}
        ("u8", Lit::Int(_)) if plain_decimal_u8(value) => {}
        _ => return None,
    }
    let prefix = match &item.vis {
        Visibility::Inherited => "",
        Visibility::Public(_) => "pub ",
        Visibility::Restricted(vis)
            if vis.in_token.is_none()
                && vis.path.is_ident("crate")
                && source.get(vis.span().byte_range()) == Some("pub(crate)") =>
        {
            "pub(crate) "
        }
        _ => return None,
    };
    (source.get(item.span().byte_range())? == format!("{prefix}const {name}: {ty} = {value};"))
        .then_some(name)
}

fn supported_file(source: &str, symbol: &str, mode: ObservationMode) -> Option<InspectedFile> {
    let collect_trace = matches!(mode, ObservationMode::Trace | ObservationMode::LocalTrace);
    if !file_dialect(source) {
        return None;
    }
    // One bounded native parse on the owned worker, with the same lexical,
    // token, group and delimiter admission as the existing symbol route.
    let file = bounded_file(source).ok()?;
    if file.shebang.is_some() || !file.attrs.is_empty() {
        return None;
    }
    let selected_parameter = if matches!(
        mode, ObservationMode::LocalDefinition | ObservationMode::LocalReferences | ObservationMode::LocalHover | ObservationMode::LocalTrace
    ) {
        file.items.iter().find_map(|item| match item {
            Item::Fn(function) if function.sig.ident == symbol => scalar_parameter(function),
            _ => None,
        })
    } else {
        None
    };
    let selected_unit_value = matches!(mode, ObservationMode::LocalDefinition | ObservationMode::LocalReferences)
        && file.items.iter().any(|item| matches!(item, Item::Fn(function)
            if function.sig.ident == symbol && function.sig.inputs.is_empty()
                && matches!(declared_return(&function.sig.output, symbol), Some(None))));
    let callback_receiver = if selected_unit_value {
        file.items.iter().find_map(|item| match item {
            Item::Fn(function) => literal_callback_receiver(function, source, symbol),
            _ => None,
        })
    } else {
        None
    };
    let dispatch = matches!(mode, ObservationMode::LocalDefinition | ObservationMode::LocalReferences)
        .then(|| enum_dispatch(&file, source, symbol))
        .flatten();
    let mut inspection = Inspect {
        source: Source::new(source),
        symbol,
        mode,
        selected_parameter,
        callback_receiver,
        selected_unit_value,
        saw_qualified: false,
        items: vec![],
        remaining: MAX_EXPR_NODES,
    };
    let mut names = BTreeSet::new();
    let mut definition = None;
    // Presence alone is not admission: the whole loop must still validate
    // one exact literal constant or discard every positional fact.
    let local_const_context = matches!(mode, ObservationMode::LocalReferences | ObservationMode::LocalTrace)
        && file.items.iter().any(|item| matches!(item, Item::Const(_)));
    let mut has_companion_const = false;
    let mut trace_peers: Vec<TracePeer> = Vec::new();
    for item in &file.items {
        let function = match item {
            Item::Fn(function) => function,
            Item::Enum(item) if dispatch.is_some() => {
                if !names.insert(item.ident.to_string()) {
                    return None;
                }
                continue;
            }
            Item::Const(constant) if matches!(mode, ObservationMode::LocalDefinition | ObservationMode::LocalHover | ObservationMode::LocalReferences | ObservationMode::LocalTrace)
                    && !has_companion_const => {
                let name = literal_companion_const(constant, source)?;
                if name == symbol || !names.insert(name) {
                    return None;
                }
                has_companion_const = true;
                continue;
            }
            _ => return None,
        };
        let sig = &function.sig;
        let name = sig.ident.to_string();
        let (visibility, header_start) = match &function.vis {
            Visibility::Inherited => (DeclarationVisibility::Private, sig.fn_token.span),
            Visibility::Public(token) => (DeclarationVisibility::Public, token.span),
            Visibility::Restricted(restricted)
                if (matches!(mode, ObservationMode::LocalDefinition | ObservationMode::LocalHover)
                    || (matches!(mode, ObservationMode::LocalReferences | ObservationMode::LocalTrace)
                        && selected_parameter.is_some())
                    || local_const_context)
                    && name == symbol
                    && restricted.in_token.is_none()
                    && restricted.path.is_ident("crate")
                    && source.get(restricted.span().byte_range()) == Some("pub(crate)") =>
            {
                (DeclarationVisibility::Crate, restricted.pub_token.span)
            }
            _ => return None,
        };
        if !function.attrs.is_empty()
            || function.modifiers.require_empty().is_err()
            || !plain_name(&name)
            || !names.insert(name)
            || sig.constness.is_some()
            || sig.asyncness.is_some()
            || !matches!(sig.safety, Safety::Default)
            || sig.abi.is_some()
            || sig.variadic.is_some()
            || sig.generics.lt_token.is_some()
            || !sig.generics.params.is_empty()
            || sig.generics.where_clause.is_some()
            || !(sig.inputs.is_empty()
                || (sig.ident == symbol && selected_parameter.is_some())
                || inspection.callback_receiver.as_deref().is_some_and(|name| sig.ident == name)
                || dispatch.as_ref().is_some_and(|shape| sig.ident == shape.function))
        {
            return None;
        }
        let explicit_return = declared_return(&sig.output, symbol)?;
        inspection.source.ident_offset(&sig.ident)?;
        if collect_trace || sig.ident == symbol {
            let (start, end) =
                inspection.span_points(header_start, function.block.brace_token.span.close())?;
            if sig.ident == symbol {
                definition = Some(Declaration {
                    start,
                    end,
                    visibility,
                    explicit_return,
                    parameter: selected_parameter,
                });
            }
            // Released peer ordering is by start line. When two declarations
            // share a line, no stable relative ordering is promised.
            if collect_trace {
                if trace_peers.last().is_some_and(|previous| {
                    previous.start.line >= start.line || previous.end > start
                }) {
                    return None;
                }
                trace_peers.push(TracePeer {
                    name: sig.ident.to_string(),
                    start,
                    end,
                });
            }
        }
        if let Some(shape) = dispatch.as_ref().filter(|shape| sig.ident == shape.function) {
            inspection.dispatch_body(function, shape)?;
        } else {
            inspection.body(function)?;
        }
    }
    // SQLite packages the release's occurrence-walk insertion order as the
    // same-line tiebreak; call walk is forward, identifier walk is reverse.
    inspection.items.sort_unstable_by(|left, right| {
        (left.role, left.point.line)
            .cmp(&(right.role, right.point.line))
            .then_with(|| match left.role {
                Role::Call => left.point.column.cmp(&right.point.column),
                Role::Usage => right.point.column.cmp(&left.point.column),
            })
    });
    if inspection
        .items
        .windows(2)
        .any(|pair| pair[0].role == pair[1].role && pair[0].point == pair[1].point)
    {
        return None;
    }
    Some(InspectedFile {
        declaration: definition?,
        saw_qualified: inspection.saw_qualified,
        locations: inspection.items,
        trace_peers,
    })
}

fn test_path(path: &str) -> bool {
    let folded = path.to_ascii_lowercase();
    let mut parts = folded.rsplit('/');
    parts
        .next()
        .unwrap_or_default()
        .split(['.', '_', '-'])
        .any(|word| matches!(word, "test" | "spec"))
        || parts.any(|dir| matches!(dir, "test" | "tests" | "__tests__"))
}

pub(crate) fn call(
    args: &Map<String, Value>,
    workspace: &str,
    paths: &BTreeSet<String>,
    eligible: impl Fn(&str) -> bool,
    read: impl FnOnce(&str) -> io::Result<Vec<u8>>,
) -> Result<Value, &'static str> {
    if args.keys().any(|key| {
        !matches!(
            key.as_str(),
            "workspace" | "action" | "symbol" | "maxResults"
        )
    }) || args.get("workspace").and_then(Value::as_str) != Some(workspace)
        || args.get("action").and_then(Value::as_str) != Some(ACTION)
    {
        return Err(REFUSED);
    }
    let symbol = args
        .get("symbol")
        .and_then(Value::as_str)
        .filter(|name| plain_query(name))
        .ok_or(REFUSED)?;
    let limit = match args.get("maxResults") {
        None => DEFAULT_MAX_RESULTS,
        Some(value) => value
            .as_f64()
            .filter(|limit| (1.0..=MAX_RESULTS as f64).contains(limit))
            .map(|limit| limit.floor() as usize)
            .ok_or(REFUSED)?,
    };
    let path = released_symbol::path_subject(paths, eligible).ok_or(REFUSED)?;
    let bytes = read(path).map_err(|_| REFUSED)?;
    if bytes.len() as u64 > MAX_FILE_BYTES || bytes.contains(&0) {
        return Err(REFUSED);
    }
    let source = std::str::from_utf8(&bytes).map_err(|_| REFUSED)?;
    inspect_owned_parse::once(REFUSED, || project(workspace, path, symbol, source, limit))
}

fn project(
    workspace: &str,
    path: &str,
    symbol: &str,
    source: &str,
    limit: usize,
) -> Result<Value, &'static str> {
    let mode = if crate::released_read::ordinary_navigation_label(path)
        && !path.split('/').any(|part| part.starts_with('.'))
    {
        ObservationMode::LocalReferences
    } else {
        ObservationMode::References
    };
    let InspectedFile {
        declaration,
        saw_qualified,
        locations,
        ..
    } = supported_file(source, symbol, mode).ok_or(REFUSED)?;
    let test = test_path(path);
    let reference_count = locations.len();
    let call_count = locations
        .iter()
        .filter(|location| location.role == Role::Call)
        .count();
    let items: Vec<_> = locations
        .iter()
        .take(limit)
        .map(|location| {
            json!({"path":path,"line":location.point.line,"column":location.point.column,
                "language":"rust","test":test,"classification":location.role.label()})
        })
        .collect();
    let definition = definition_row(path, symbol, source, declaration.start, declaration.end);
    let text = if saw_qualified {
        "Listed literal bare or current-module name occurrences in the explicitly granted Rust file. Call and usage labels are syntactic, not resolved references."
    } else {
        "Listed bare name occurrences in the explicitly granted Rust file. Call and usage labels are syntactic, not resolved references."
    };
    Ok(json!({
        "isError":false,
        "content":[{"type":"text","text":text}],
        "structuredContent":{
            "ok":true,"workspace":workspace,"action":ACTION,"symbol":symbol,
            "definitions":[definition],"items":items,
            "matchCount":reference_count,"referenceCount":reference_count,
            "callCount":call_count,"truncated":reference_count>limit,
            "coverage":"explicitSingleRustFileGrant","syntaxOnly":true,
            "semanticResolution":false,"completeRepositoryEvidence":false,
            "notInspected":["otherFiles","repositoryIndex","languageServers","symbolBindings","sourceExcerpts"]
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    // Identical test input and exact position/type/counter projections from
    // the pinned public wire in replay-released-references-evidence.mjs.
    const SIMPLE: &str = concat!(
        "// Inert Rust fixture 🦀\r\n",
        "pub fn selected() -> u8 { 7 }\r\n",
        "pub fn value() { let callback = selected; }\r\n",
        "pub fn direct() -> u8 { selected() }\r\n",
        "pub fn twice() -> u8 { /* 🐝 */ selected() + selected() }\r\n",
        "pub fn standalone() {}\r\n",
        "pub fn note() -> &'static str { \"selected()\" } // selected()\r\n",
        "pub fn same_line_value() {}\r\n",
        "pub fn visit_values() { let a = same_line_value; let b = same_line_value; }\r\n"
    );
    const SIMPLE_SHA: &str = "3255a165791faeecb66267b50fe62ef134b6fc42505586be15b4846b83475e6b";
    const COMPLEX: &str = concat!(
        "pub fn chosen() -> u8 { 7 }\r\n",
        "pub fn direct() -> u8 { chosen() }\r\n",
        "mod other { pub fn chosen() -> u8 { 8 } }\r\n",
        "pub fn qualified() -> u8 { other::chosen() }\r\n",
        "pub fn shadow() -> u8 { let chosen = || 9; chosen() }\r\n",
        "struct Widget;\r\n",
        "impl Widget { fn chosen(self) -> u8 { 0 } }\r\n",
        "pub fn method() -> u8 { Widget.chosen() }\r\n",
        "use other::chosen as imported;\r\n",
        "pub fn forbidden_lookalikes() -> &'static str { \"chosen()\" } // chosen()\r\n",
        "pub fn tokens() { let _ = stringify!(chosen); }\r\n"
    );

    fn paths(values: &[&str]) -> BTreeSet<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    fn query(symbol: &str, cap: Option<Value>) -> Map<String, Value> {
        let mut request =
            json!({"workspace":"reference-fixture","action":"references","symbol":symbol})
                .as_object()
                .unwrap()
                .clone();
        if let Some(cap) = cap {
            request.insert("maxResults".to_owned(), cap);
        }
        request
    }

    fn receipt(symbol: &str, cap: Option<Value>, source: &[u8]) -> Result<Value, &'static str> {
        call(
            &query(symbol, cap),
            "reference-fixture",
            &paths(&["src/lib.rs"]),
            |path| path == "src/lib.rs",
            |path| {
                assert_eq!(path, "src/lib.rs");
                Ok(source.to_vec())
            },
        )
    }

    fn item(line: usize, column: usize, role: &str) -> Value {
        json!({"path":"src/lib.rs","line":line,"column":column,"classification":role,"language":"rust","test":false})
    }

    fn definition(name: &str, line: usize, end_column: usize) -> Value {
        json!({"name":name,"qualifiedName":name,"kind":"function","path":"src/lib.rs","line":line,
            "column":1,"endLine":line,"endColumn":end_column,"language":"rust","test":false,"sourceSha256":SIMPLE_SHA})
    }

    #[test]
    fn reference_parentheses_keep_token_columns_and_leave_other_modes_unchanged() {
        let source = concat!(
            "fn selected() -> u8 { 7 }\r\n",
            "fn calls() -> u8 { /* 🐝 */ (selected() + selected()) }\r\n",
            "fn values() { let first = ((selected)); let second = (selected); }\r\n",
        );
        let response = receipt("selected", None, source.as_bytes()).unwrap();
        let report = &response["structuredContent"];
        let cols = |line: usize| {
            let row = source.lines().nth(line - 1).unwrap();
            row.match_indices("selected")
                .map(|(byte, _)| row[..byte].encode_utf16().count() + 1)
                .collect::<Vec<_>>()
        };
        let calls = cols(2);
        let values = cols(3);
        assert_eq!(
            report["items"],
            json!([
                item(2, calls[0], "call"),
                item(2, calls[1], "call"),
                item(3, values[1], "usage"),
                item(3, values[0], "usage")
            ])
        );
        assert_eq!(report["callCount"], 2);
        assert_eq!(report["referenceCount"], 4);
        assert!(!response.to_string().contains("🐝"));
        assert!(supported_file(source, "selected", ObservationMode::Anchor).is_none());
        assert!(supported_file(source, "selected", ObservationMode::Trace).is_none());

        for body in [
            "(selected)()",
            "(selected,)",
            "({ selected() })",
            "(crate::selected())",
            "(stringify!(selected))",
        ] {
            let unsuitable = format!("fn selected() {{}}\nfn peer() {{ {body}; }}");
            assert_eq!(
                receipt("selected", None, unsuitable.as_bytes()),
                Err(REFUSED),
                "{body}"
            );
        }
        let too_deep = format!(
            "fn selected() {{}} fn peer() {{ {}selected(){}; }}",
            "(".repeat(MAX_EXPR_DEPTH + 1),
            ")".repeat(MAX_EXPR_DEPTH + 1)
        );
        assert_eq!(receipt("selected", None, too_deep.as_bytes()), Err(REFUSED));
    }

    #[test]
    fn pinned_call_and_value_projections_preserve_exact_order_caps_and_totals() {
        let all = [
            item(4, 25, "call"),
            item(5, 33, "call"),
            item(5, 46, "call"),
            item(3, 33, "usage"),
        ];
        for (limit, length) in [(None, 4), (Some(json!(1)), 1), (Some(json!(2.8)), 2)] {
            let reply = receipt("selected", limit, SIMPLE.as_bytes()).unwrap();
            let facts = &reply["structuredContent"];
            assert_eq!(facts["definitions"], json!([definition("selected", 2, 30)]));
            assert_eq!(facts["items"], json!(&all[..length]));
            assert_eq!(facts["matchCount"], 4);
            assert_eq!(facts["referenceCount"], 4);
            assert_eq!(facts["callCount"], 3);
            assert_eq!(facts["truncated"], length < all.len());
            assert_eq!(facts["coverage"], "explicitSingleRustFileGrant");
            assert_eq!(facts["semanticResolution"], false);
            assert_eq!(facts["completeRepositoryEvidence"], false);
            assert!(facts.get("index").is_none());
            assert!(!reply.to_string().contains("let callback"));
            assert!(!reply.to_string().contains("🐝"));
        }
    }

    #[test]
    fn pinned_right_to_left_same_line_usages_and_supported_zero() {
        let items = [item(9, 58, "usage"), item(9, 33, "usage")];
        for cap in [1, 2] {
            let reply = receipt("same_line_value", Some(json!(cap)), SIMPLE.as_bytes()).unwrap();
            let facts = &reply["structuredContent"];
            assert_eq!(
                facts["definitions"],
                json!([definition("same_line_value", 8, 28)])
            );
            assert_eq!(facts["items"], json!(&items[..cap]));
            assert_eq!(facts["matchCount"], 2);
            assert_eq!(facts["referenceCount"], 2);
            assert_eq!(facts["callCount"], 0);
            assert_eq!(facts["truncated"], cap == 1);
        }
        let found = receipt("standalone", None, SIMPLE.as_bytes()).unwrap();
        let facts = &found["structuredContent"];
        assert_eq!(
            facts["definitions"],
            json!([definition("standalone", 6, 23)])
        );
        assert_eq!(facts["items"], json!([]));
        assert_eq!(facts["referenceCount"], 0);
        assert_eq!(facts["truncated"], false);
        assert!(receipt("unknown_symbol", None, SIMPLE.as_bytes()).is_err());
    }

    #[test]
    fn unsupported_items_bindings_and_hidden_shapes_never_produce_partial_counts() {
        assert!(receipt("chosen", None, COMPLEX.as_bytes()).is_err());
        for source in [
            "fn selected(){} fn selected(){}",
            "fn selected(){} fn other(){ let selected = 7; selected(); }",
            "fn selected(){} fn other(){ let (a,b) = selected; }",
            "fn selected(){} fn other(){ let b: u8 = selected; }",
            "fn selected(){} fn other(){ let mut b = selected; }",
            "fn selected(){} use some::source;",
            "fn selected(){} mod latent { fn same(){} }",
            "fn selected(){} fn other(){ Some.selected(); }",
            "fn selected(){} fn other(){ module::selected(); }",
            "fn selected(){} fn other(){ (selected)(); }",
            "fn selected(){} fn other(){ f(selected); }",
            "fn selected(){} fn other(){ quote!(selected); }",
            "fn selected(){} #[cfg(a)] fn hidden(){}",
            "fn selected(){} fn other(){ #[cfg(a)] let b = selected; }",
            "fn selected(){} fn r#other(){}",
            "fn selected(){} fn åselected(){}",
            "fn selected(){} fn other(){ åselected(); }",
            "fn selected(){} fn other(){ let _ = selected; }",
            "fn selected(){} fn other(s: u8){}",
            "fn selected(){} async fn other(){}",
            "fn selected(){} fn other()-> (){} fn malformed(",
            "fn selected(){}\rfn other(){ selected() }",
            "\u{feff}fn selected(){}",
            "fn selected(){}\0",
        ] {
            assert_eq!(
                receipt("selected", None, source.as_bytes()),
                Err(REFUSED),
                "{source}"
            );
        }
        assert!(receipt("selected", None, &[0xff]).is_err());
        assert!(receipt("selected", None, &vec![b' '; MAX_FILE_BYTES as usize + 1]).is_err());
        let excessive = format!(
            "fn selected(){{}} fn other(){{ {} }}",
            "selected + ".repeat(60) + "0"
        );
        assert!(receipt("selected", None, excessive.as_bytes()).is_err());
    }

    #[test]
    fn public_shape_scope_and_grant_are_checked_before_any_read() {
        let place = paths(&["src/lib.rs"]);
        let read = |_: &str| panic!("unauthorized call attempted a read");
        let denied = |args, paths, eligible| {
            call(&args, "reference-fixture", &paths, |_: &str| eligible, read)
        };
        let base = query("selected", None);
        for (key, value) in [
            ("action", json!("symbol")),
            ("workspace", json!("other")),
            ("workspace", Value::Null),
            ("work_id", json!("synthetic-other-work")),
            ("path", json!("src/lib.rs")),
            ("line", json!(2)),
            ("column", json!(2)),
            ("paths", json!(["src/lib.rs"])),
            ("source", json!("fn selected() {}")),
            ("symbol", json!("other::selected")),
            ("symbol", json!("r#selected")),
            ("symbol", json!("選selected")),
            ("symbol", json!("u8")),
            ("symbol", json!("pub")),
            ("symbol", json!("")),
            ("maxResults", json!(0)),
            ("maxResults", json!(1001)),
            ("maxResults", json!("2")),
            ("maxResults", Value::Null),
        ] {
            let mut invalid = base.clone();
            invalid.insert(key.to_owned(), value);
            assert_eq!(denied(invalid, place.clone(), true), Err(REFUSED));
        }
        assert_eq!(denied(base.clone(), place, false), Err(REFUSED));
        for unapproved in [
            paths(&[]),
            paths(&[".rs"]),
            paths(&["note.txt"]),
            paths(&["a.rs", "b.rs"]),
        ] {
            assert_eq!(denied(base.clone(), unapproved, true), Err(REFUSED));
        }
    }

    #[test]
    fn fresh_digest_and_exact_read_receipt_remain_file_only_and_redacted() {
        let selected = "src/tests/demo.rs";
        let read_count = Cell::new(0);
        let run = |source: &str| {
            call(
                &query("selected", None),
                "reference-fixture",
                &paths(&[selected]),
                |path| path == selected,
                |path| {
                    assert_eq!(path, selected);
                    read_count.set(read_count.get() + 1);
                    Ok(source.as_bytes().to_vec())
                },
            )
            .unwrap()
        };
        let initial = "fn selected() { selected() } // NEVER_RETURN_COMMENT";
        let current = initial.replace("NEVER_RETURN_COMMENT", "NEVER_RETURN_ANOTHER");
        for source in [initial, &current] {
            let reply = run(source);
            let facts = &reply["structuredContent"];
            let def = &facts["definitions"][0];
            let occurrence = &facts["items"][0];
            assert_eq!(
                def["sourceSha256"],
                format!("{:x}", Sha256::digest(source.as_bytes()))
            );
            assert_eq!(def["test"], true);
            assert_eq!(occurrence["test"], true);
            assert_eq!(occurrence["path"], selected);
            for row in [def, occurrence] {
                for key in ["text", "provider", "confidence"] {
                    assert!(row.get(key).is_none());
                }
            }
            assert!(!reply.to_string().contains("NEVER_RETURN"));
        }
        assert_eq!(read_count.get(), 2);
    }
}

pub(crate) const DEFINITION: &str = "definition";
pub(crate) const HOVER: &str = "hover";
pub(crate) const TRACE: &str = "trace";
const DEFINITION_REFUSED: &str = "Structural definition unavailable. Select a bare function use by exact path, line, column and name in the sole granted Rust file.";

const HOVER_REFUSED: &str = "Structural hover unavailable. Select a bare function use by exact path, line, column and name in the sole granted Rust file.";

pub(crate) fn augment_anchored_tool(mut tool: Value) -> Value {
    if let Some(desc) = tool["description"].as_str() {
        tool["description"] = json!(format!(
            "{desc} Local stdio definition and hover accept an exact file path, 1-based UTF-16 line/column and symbol for a matching simple in-file use. Hover adds a normalized declaration signature, not inferred types, source bodies, or documentation. Neither resolves bindings or invokes a language server. Local stdio trace returns positive bare call sites, enclosing functions, and same-file peers for a unique simple function when the earlier single-file Rust grant admits it. Does not traverse imports, tests, graph edges, or other files."
        ));
    }
    let schema = &mut tool["inputSchema"];
    schema["properties"]["action"]["enum"] =
        json!(["symbol", ACTION, DEFINITION, HOVER, TRACE, IMPLEMENTATION]);
    schema["properties"]["action"]["description"] = json!(
        "symbol: top-level declaration; references: single-file syntactic positions; definition: structural declaration at a verified single-file use; hover: normalized function signature at a verified single-file use; trace: bounded positive same-file direct call evidence; implementation: select the trait in one exact same-file impl, or in its declaration when exactly one supported impl exists; up to two unit marker impls, one marker impl for a struct with one or two private scalar fields or an enum with one to four unit variants, or one unit-struct impl with a matching &self method that is empty or returns one plain bool or u8 literal, or one named-struct impl with a matching &self method reading its own plain bool or u8 field; structural fallback only."
    );
    schema["properties"]["path"] = json!({"type":"string","minLength":1,"maxLength":240});
    schema["properties"]["line"] = json!({"type":"integer","minimum":1,"maximum":10000000});
    schema["properties"]["column"] = schema["properties"]["line"].clone();
    schema["if"] = json!({"properties":{"action":{"enum":[DEFINITION,HOVER,IMPLEMENTATION]}}});
    schema["then"] = json!({"required":["path","line","column"],"not":{"required":["maxResults"]}});
    schema["else"] = json!({"not":{"anyOf":[{"required":["path"]},{"required":["line"]},{"required":["column"]}]}});
    schema["properties"]["maxDepth"] = json!({"type":"integer","const":1,"description":"Direct single-file trace only. No graph is traversed."});
    schema["allOf"] = json!([{"if":{"not":{"properties":{"action":{"const":TRACE}}}}, "then":{"not":{"required":["maxDepth"]}}}]);
    tool
}

fn definition_row(path: &str, symbol: &str, source: &str, start: Point, end: Point) -> Value {
    json!({"name":symbol,"qualifiedName":symbol,"kind":"function",
        "path":path,"line":start.line,"column":start.column,"endLine":end.line,
        "endColumn":end.column,"language":"rust","test":test_path(path),
        "sourceSha256":format!("{:x}", Sha256::digest(source.as_bytes()))})
}

// Header and body spellings are checked after the bounded Rust parse.
// In particular comments and attributes are not treated as layout because
// the syntax tree alone may not distinguish them from an empty body.
const IMPLEMENTATION_LAYOUT: [char; 4] = [' ', '\t', '\r', '\n'];

fn implementation_block<'a>(spelling: &'a str, expected_header: &str) -> Option<&'a str> {
    let (header, rest) = spelling.split_once('{')?;
    if header.trim_end_matches(IMPLEMENTATION_LAYOUT) != expected_header {
        return None;
    }
    Some(rest.strip_suffix('}')?.trim_matches(IMPLEMENTATION_LAYOUT))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReceiverReturn {
    Unit,
    Bool,
    U8,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ReceiverMethod<'a> {
    name: &'a str,
    output: ReceiverReturn,
}

fn receiver_method_header(header: &str) -> Option<ReceiverMethod<'_>> {
    let (name, output) = header.strip_prefix("fn ")?.split_once("(&self)")?;
    let output = match output {
        "" => ReceiverReturn::Unit,
        " -> bool" => ReceiverReturn::Bool,
        " -> u8" => ReceiverReturn::U8,
        _ => return None,
    };
    (plain_query(name) && name != "gen").then_some(ReceiverMethod { name, output })
}

fn required_receiver_method(body: &str) -> Option<Option<ReceiverMethod<'_>>> {
    if body.is_empty() {
        return Some(None);
    }
    receiver_method_header(body.strip_suffix(';')?).map(Some)
}

fn provided_receiver_method(body: &str) -> Option<Option<(ReceiverMethod<'_>, Option<&str>)>> {
    if body.is_empty() {
        return Some(None);
    }
    let header = body
        .split_once('{')?
        .0
        .trim_end_matches(IMPLEMENTATION_LAYOUT);
    let method = receiver_method_header(header)?;
    let tail = implementation_block(body, header)?;
    if let Some(field) = tail.strip_prefix("self.").filter(|name| plain_query(name) && *name != "gen") {
        return Some(Some((method, Some(field))));
    }
    let valid = match method.output {
        ReceiverReturn::Unit => tail.is_empty(),
        ReceiverReturn::Bool => matches!(tail, "true" | "false"),
        ReceiverReturn::U8 => {
            // Check only written literal spelling and range; never evaluate a body.
            plain_decimal_u8(tail)
        }
    };
    valid.then_some(Some((method, None)))
}

// Accept at most two distinct private primitive fields. Check each spelling in
// source order: comments, attributes and compound types are not layout.
fn scalar_marker_struct_fields(
    item: &syn::ItemStruct,
    spelling: &str,
    visibility: &[&str],
) -> Option<Vec<(String, ReceiverReturn)>> {
    let syn::Fields::Named(fields) = &item.fields else {
        return None;
    };
    if !(1..=2).contains(&fields.named.len()) {
        return None;
    }
    let Some(body) = visibility.iter().find_map(|prefix| {
        implementation_block(spelling, &format!("{prefix}struct {}", item.ident))
    }) else {
        return None;
    };
    let mut members = body.strip_suffix(',').unwrap_or(body).split(',');
    let mut previous = None;
    let mut receiver_fields = Vec::new();
    for (index, field) in fields.named.iter().enumerate() {
        let (Some(name), Some(scalar), Some(spelling)) =
            (&field.ident, simple_type_ident(&field.ty), members.next())
        else {
            return None;
        };
        if !field.attrs.is_empty()
            || !matches!(field.vis, Visibility::Inherited)
            || !plain_query(&name.to_string())
            || name == "gen"
            || previous == Some(name)
            || !primitive(&scalar.to_string())
        {
            return None;
        }
        let spelling = if index == 0 { spelling } else { spelling.trim_start_matches(IMPLEMENTATION_LAYOUT) };
        if spelling != format!("{name}: {scalar}") {
            return None;
        }
        let output = match scalar.to_string().as_str() {
            "bool" => Some(ReceiverReturn::Bool),
            "u8" => Some(ReceiverReturn::U8),
            _ => None,
        };
        if let Some(output) = output {
            receiver_fields.push((name.to_string(), output));
        }
        previous = Some(name);
    }
    members.next().is_none().then_some(receiver_fields)
}

// A closed enum can implement the same local marker without resolving any
// paths or enumerating/reporting its variants.
fn unit_variant_enum(item: &syn::ItemEnum, spelling: &str, visibility: &[&str]) -> bool {
    if !(1..=4).contains(&item.variants.len()) {
        return false;
    }
    let Some(body) = visibility.iter().find_map(|prefix| {
        implementation_block(spelling, &format!("{prefix}enum {}", item.ident))
    }) else {
        return false;
    };
    let mut members = body.strip_suffix(',').unwrap_or(body).split(',');
    let mut names = BTreeSet::new();
    for (index, variant) in item.variants.iter().enumerate() {
        let name = variant.ident.to_string();
        let Some(member) = members.next() else {
            return false;
        };
        let member = if index == 0 {
            member
        } else {
            member.trim_start_matches(IMPLEMENTATION_LAYOUT)
        };
        if !variant.attrs.is_empty()
            || !matches!(variant.fields, syn::Fields::Unit)
            || variant.discriminant.is_some()
            || !plain_query(&name)
            || name == "gen"
            || member != name
            || !names.insert(name)
        {
            return false;
        }
    }
    members.next().is_none()
}

// Observe only explicit supported impls in the one granted file. Check the
// whole subset, but return only the anchored impl. Two impls must still be
// unit marker impls; a scalar-field struct or closed enum needs one marker impl.
fn marker_implementation(
    workspace: &str,
    path: &str,
    symbol: &str,
    source: &str,
    anchor: Point,
) -> Option<Value> {
    if !file_dialect(source) {
        return None;
    }
    let file = bounded_file(source).ok()?;
    if file.shebang.is_some() || !file.attrs.is_empty() {
        return None;
    }
    let expected = match file.items.len() {
        3 => 1,
        5 => 2,
        _ => return None,
    };
    let pos = Source::new(source);
    let mut declaration = None;
    let mut implementors = BTreeSet::new();
    let mut implementations = BTreeSet::new();
    let mut selected = None;
    let mut has_marker_only_type = false;
    let mut scalar_fields = None;
    let visibility = ["", "pub ", "pub(crate) "];
    for item in &file.items {
        let range = item.span().byte_range();
        let spelling = source.get(range.clone())?;
        match item {
            Item::Trait(t) if declaration.is_none() && t.ident == symbol && t.attrs.is_empty() => {
                let body = visibility.iter().find_map(|prefix| {
                    implementation_block(spelling, &format!("{prefix}trait {symbol}"))
                })?;
                let required = required_receiver_method(body)?;
                let on_declaration = pos.point(pos.ident_offset(&t.ident)?)? == anchor;
                declaration = Some((pos.point(range.start)?, pos.point(range.end)?, required, on_declaration));
            }
            Item::Struct(t) if t.attrs.is_empty() => {
                let name = t.ident.to_string();
                if !plain_query(&name) || name == symbol {
                    return None;
                }
                if !visibility
                    .iter()
                    .any(|prefix| spelling == format!("{prefix}struct {name};"))
                {
                    if expected != 1 {
                        return None;
                    }
                    scalar_fields = Some(scalar_marker_struct_fields(t, spelling, &visibility)?);
                }
                if !implementors.insert(name) {
                    return None;
                }
            }
            Item::Enum(t) if t.attrs.is_empty() && expected == 1 => {
                let name = t.ident.to_string();
                if !plain_query(&name)
                    || name == symbol
                    || !unit_variant_enum(t, spelling, &visibility)
                    || !implementors.insert(name)
                {
                    return None;
                }
                has_marker_only_type = true;
            }
            Item::Impl(i) if i.attrs.is_empty() => {
                let (trait_path, _) = i.trait_.as_ref()?;
                let target = simple_ident(trait_path)?;
                let name = simple_type_ident(&i.self_ty)?.to_string();
                if target != symbol {
                    return None;
                }
                let body = implementation_block(spelling, &format!("impl {symbol} for {name}"))?;
                let provided = provided_receiver_method(body)?;
                if (expected == 2 && provided.is_some()) || !implementations.insert(name.clone()) {
                    return None;
                }
                let on_impl = pos.point(pos.ident_offset(target)?)? == anchor;
                if on_impl || expected == 1 {
                    selected = Some((
                        name,
                        pos.point(range.start)?,
                        pos.point(range.end)?,
                        provided,
                        on_impl,
                    ));
                }
            }
            _ => return None,
        }
    }
    let (name, start, end, provided, on_impl) = selected?;
    let (a, b, required, on_declaration) = declaration?;
    if !(on_impl || (expected == 1 && on_declaration)) {
        return None;
    }
    let receiver_matches = match (required, provided) {
        (None, None) => true,
        (Some(required), Some((provided, field)))
            if required == provided && expected == 1 && !has_marker_only_type =>
        {
            match (scalar_fields.as_ref(), field) {
                (None, None) => true,
                (Some(fields), Some(field)) => fields.iter().any(|(name, ty)| {
                    name == field && *ty == required.output
                }),
                _ => false,
            }
        }
        _ => false,
    };

    if implementors.len() != expected
        || implementors != implementations
        || !receiver_matches
        || required.is_some_and(|method| method.name == symbol || method.name == name)
    {
        return None;
    }
    let mut definition = definition_row(path, symbol, source, a, b);
    definition["kind"] = json!("trait");
    Some(json!({
        "isError":false,"content":[{"type":"text","text":"Located one explicit impl for the selected trait in the same granted Rust file. This is structural evidence, not language-server resolution."}],
        "structuredContent":{"ok":true,"workspace":workspace,"action":IMPLEMENTATION,"symbol":symbol,
        "definitions":[definition],"definitionCount":1,"fallbackResultKind":"symbol",
        "anchor":{"path":path,"line":anchor.line,"column":anchor.column},
        "structuralImplementation":{"trait":symbol,"implementor":name,"path":path,
             "line":start.line,"column":start.column,"endLine":end.line,"endColumn":end.column},
        "coverage":"explicitSingleRustFileGrant","syntaxOnly":true,
        "semanticResolution":false,"completeRepositoryEvidence":false,"languageServerAttempted":false}
    }))
}

pub(crate) fn anchored_call(
    args: &Map<String, Value>,
    workspace: &str,
    paths: &BTreeSet<String>,
    eligible: impl Fn(&str) -> bool,
    read: impl FnOnce(&str) -> io::Result<Vec<u8>>,
) -> Result<Value, &'static str> {
    let (action, refused) = match args.get("action").and_then(Value::as_str) {
        Some(DEFINITION) => (DEFINITION, DEFINITION_REFUSED),
        Some(HOVER) => (HOVER, HOVER_REFUSED),
        Some(IMPLEMENTATION) => (IMPLEMENTATION, IMPLEMENTATION_REFUSED),
        _ => return Err(DEFINITION_REFUSED),
    };
    if args.keys().any(|k| {
        !matches!(
            k.as_str(),
            "workspace" | "action" | "symbol" | "path" | "line" | "column"
        )
    }) || args.get("workspace").and_then(Value::as_str) != Some(workspace)
    {
        return Err(refused);
    }
    let path = released_symbol::path_subject(paths, eligible)
        .filter(|p| args.get("path").and_then(Value::as_str) == Some(*p))
        .ok_or(refused)?;
    let symbol = args
        .get("symbol")
        .and_then(Value::as_str)
        .filter(|v| plain_query(v))
        .ok_or(refused)?;
    let coordinate = |name| {
        args.get(name)
            .and_then(Value::as_f64)
            .filter(|n| n.fract() == 0.0 && (1.0..=10_000_000.0).contains(n))
            .map(|n| n as usize)
            .ok_or(refused)
    };
    let anchor = Point {
        line: coordinate("line")?,
        column: coordinate("column")?,
    };
    if action == IMPLEMENTATION
        && (!crate::released_read::ordinary_navigation_label(path)
            || path.split('/').any(|p| p.starts_with('.')))
    {
        return Err(refused);
    }
    let bytes = read(path).map_err(|_| refused)?;
    if bytes.len() as u64 > MAX_FILE_BYTES || bytes.contains(&0) {
        return Err(refused);
    }
    let source = std::str::from_utf8(&bytes).map_err(|_| refused)?;
    let ordinary = crate::released_read::ordinary_navigation_label(path)
        && !path.split('/').any(|part| part.starts_with('.'));
    let mode = match (action, ordinary) {
        (DEFINITION, true) => ObservationMode::LocalDefinition,
        (HOVER, true) => ObservationMode::LocalHover,
        _ => ObservationMode::Anchor,
    };
    inspect_owned_parse::once(refused, || {
        if action == IMPLEMENTATION {
            return marker_implementation(workspace, path, symbol, source, anchor).ok_or(refused);
        }
        let InspectedFile {
            declaration,
            locations,
            ..
        } = supported_file(source, symbol, mode).ok_or(refused)?;
        let loc = locations
            .iter()
            .find(|loc| loc.point == anchor)
            .ok_or(refused)?;
        let mut response = json!({
            "isError":false,
            "content":[{"type":"text","text":"Located the structural definition for this bare in-file use. No language server or binding resolution was attempted."}],
            "structuredContent":{
                "ok":true,"workspace":workspace,"action":action,"symbol":symbol,
                "definitions":[definition_row(path,symbol,source,declaration.start,declaration.end)],"definitionCount":1,
                "fallbackResultKind":"symbol",
                "anchor":{"path":path,"line":anchor.line,"column":anchor.column,"classification":loc.role.label()},
                "coverage":"explicitSingleRustFileGrant","syntaxOnly":true,
                "semanticResolution":false,"completeRepositoryEvidence":false,
                "languageServerAttempted":false
            }
        });
        if action == HOVER {
            let signature = declaration.structural_signature(symbol);
            response["content"][0]["text"] = json!(format!(
                "{signature}
Structural declaration only. No language server or binding resolution was attempted."
            ));
            // Release with no provider replies with symbol fallback facts;
            // this is an explicitly named Rust projection, not an LSP hover.
            response["structuredContent"]["structuralHover"] = json!({
                "signature":signature,
                "visibility": declaration.visibility.label(),
                "explicitReturnType":declaration.explicit_return,
                "parameterCount":usize::from(declaration.parameter.is_some())
            });
        }
        Ok(response)
    })
}

#[cfg(test)]
mod definition_tests {
    use super::*;

    #[test]
    fn anchor_must_be_the_exact_name_start_in_the_owned_file() {
        let source = "pub fn chosen() {}\r\npub fn user() { /* 🦀 */ chosen() }\r\n";
        let (path, symbol) = ("src/lib.rs", "chosen");
        let grant = BTreeSet::from([path.to_owned()]);
        let column = source
            .lines()
            .nth(1)
            .unwrap()
            .split("chosen")
            .next()
            .unwrap()
            .encode_utf16()
            .count()
            + 1;
        let mut input = json!({"workspace":"owned","action":DEFINITION,"path":path,"symbol":symbol,"line":2,"column":column});
        let call = |v: &Value| {
            anchored_call(
                v.as_object().unwrap(),
                "owned",
                &grant,
                |_| true,
                |_| Ok(source.as_bytes().to_vec()),
            )
        };
        let valid = call(&input).unwrap();
        assert_eq!(
            valid["structuredContent"]["anchor"]["classification"],
            "call"
        );
        assert_eq!(valid["structuredContent"]["definitions"][0]["line"], 1);
        let crate_visible = source.replacen("pub fn", "pub(crate) fn", 1);
        let crate_result = anchored_call(
            input.as_object().unwrap(),
            "owned",
            &grant,
            |_| true,
            |_| Ok(crate_visible.as_bytes().to_vec()),
        )
        .unwrap();
        assert_eq!(crate_result["structuredContent"]["definitions"][0]["line"], 1);
        assert!(crate_result["structuredContent"].get("structuralHover").is_none());
        let qualified = crate_visible.replace("*/ chosen()", "*/ self::chosen()");
        let mut use_terminal = input.clone();
        use_terminal["column"] = json!(column + 6);
        let selected = anchored_call(
            use_terminal.as_object().unwrap(),
            "owned",
            &grant,
            |_| true,
            |_| Ok(qualified.as_bytes().to_vec()),
        )
        .unwrap();
        assert_eq!(
            selected["structuredContent"]["anchor"],
            json!({"path":path,"line":2,"column":column + 6,"classification":"call"})
        );
        assert_eq!(selected["structuredContent"]["definitions"][0]["line"], 1);
        assert!(selected["structuredContent"].get("structuralHover").is_none());
        assert_eq!(
            anchored_call(
                input.as_object().unwrap(),
                "owned",
                &grant,
                |_| true,
                |_| Ok(qualified.as_bytes().to_vec()),
            ),
            Err(DEFINITION_REFUSED)
        );
        input["column"] = json!(column + 1);
        assert_eq!(call(&input), Err(DEFINITION_REFUSED));
        input["path"] = json!("src/foreign.rs");
        assert_eq!(
            anchored_call(
                input.as_object().unwrap(),
                "owned",
                &grant,
                |_| true,
                |_| panic!("off-scope request read bytes")
            ),
            Err(DEFINITION_REFUSED)
        );
    }
}

#[cfg(test)]
mod hover_tests {
    use super::*;

    #[test]
    fn crate_visible_hover_is_anchored_redacted_and_ordinary_only() {
        let path = "src/lib.rs";
        let source =
            "pub(crate) fn picked() -> u16 { 41 }\r\nfn caller() -> u16 { /* 🐝 */ picked() }\r\n";
        let grant = BTreeSet::from([path.to_owned()]);
        let args = json!({"workspace":"w","action":HOVER,"symbol":"picked","path":path,"line":2,"column":31});
        let mut reads = 0;
        let answer = anchored_call(
            args.as_object().unwrap(),
            "w",
            &grant,
            |_| true,
            |read| {
                assert_eq!(read, path);
                reads += 1;
                Ok(source.as_bytes().to_vec())
            },
        )
        .unwrap();
        assert_eq!(reads, 1);
        let facts = &answer["structuredContent"];
        assert_eq!(
            facts["definitions"],
            json!([definition_row(
                path,
                "picked",
                source,
                Point { line: 1, column: 1 },
                Point {
                    line: 1,
                    column: 37
                }
            )])
        );
        assert_eq!(
            facts["anchor"],
            json!({"path":path,"line":2,"column":31,"classification":"call"})
        );
        assert_eq!(
            facts["structuralHover"],
            json!({"signature":"pub(crate) fn picked() -> u16",
            "visibility":"crate","explicitReturnType":"u16","parameterCount":0})
        );
        assert_eq!(facts["semanticResolution"], false);
        assert!(!answer.to_string().contains("{ 41 }"));
        assert!(!answer.to_string().contains("🐝"));
        for (path, action, column, expected) in [
            ("src/.hidden.rs", DEFINITION, 31, DEFINITION_REFUSED),
            (path, HOVER, 32, HOVER_REFUSED),
            ("src/.hidden.rs", HOVER, 31, HOVER_REFUSED),
        ] {
            let args = json!({"workspace":"w","action":action,"symbol":"picked","path":path,"line":2,"column":column});
            assert_eq!(
                anchored_call(
                    args.as_object().unwrap(),
                    "w",
                    &BTreeSet::from([path.to_owned()]),
                    |_| true,
                    |_| Ok(source.as_bytes().to_vec())
                ),
                Err(expected)
            );
        }
        for unchanged in [
            ObservationMode::References,
            ObservationMode::Anchor,
            ObservationMode::Trace,
        ] {
            assert!(supported_file(source, "picked", unchanged).is_none());
        }
        let restricted_other = source.replace("fn caller()", "pub(crate) fn caller()");
        assert!(supported_file(&restricted_other, "picked", ObservationMode::LocalHover).is_none());
    }

    #[test]
    fn hover_only_formats_the_checked_declaration_subset() {
        for (input, expected, output) in [
            (
                "pub fn chosen() { }
pub fn caller() { chosen() }",
                "pub fn chosen()",
                Value::Null,
            ),
            (
                "fn chosen() -> () { }
fn caller() { chosen() }",
                "fn chosen() -> ()",
                json!("()"),
            ),
            (
                "fn chosen() -> &'static str { \"ONLY_BODY_CANARY\" }
fn caller() { let value = chosen; }",
                "fn chosen() -> &'static str",
                json!("&'static str"),
            ),
        ] {
            let p = "src/lib.rs";
            let grant = BTreeSet::from([p.to_owned()]);
            let column = input
                .lines()
                .nth(1)
                .unwrap()
                .split("chosen")
                .next()
                .unwrap()
                .encode_utf16()
                .count()
                + 1;
            let args = json!({"workspace":"w","action":HOVER,"symbol":"chosen","path":p,"line":2,"column":column});
            let r = anchored_call(
                args.as_object().unwrap(),
                "w",
                &grant,
                |_| true,
                |_| Ok(input.as_bytes().to_vec()),
            )
            .unwrap();
            assert_eq!(
                r["structuredContent"]["structuralHover"]["signature"],
                expected
            );
            assert_eq!(
                r["structuredContent"]["structuralHover"]["explicitReturnType"],
                output
            );
            assert!(!r.to_string().contains("ONLY_BODY_CANARY"));
            assert!(r["structuredContent"].get("hover").is_none());
        }
    }
}

const TRACE_REFUSED: &str = "Structural trace unavailable. One exact Rust file and a supported function with an evidenced bare call are required; other files and indirect relationships are not inspected.";
const MAX_TRACE_BYTES: usize = 224 * 1024;

pub(crate) fn trace_call(
    args: &Map<String, Value>,
    workspace: &str,
    paths: &BTreeSet<String>,
    eligible: impl Fn(&str) -> bool,
    read: impl FnOnce(&str) -> io::Result<Vec<u8>>,
) -> Result<Value, &'static str> {
    if args.keys().any(|k| {
        !matches!(
            k.as_str(),
            "workspace" | "action" | "symbol" | "maxResults" | "maxDepth"
        )
    }) || args.get("workspace").and_then(Value::as_str) != Some(workspace)
        || args.get("action").and_then(Value::as_str) != Some(TRACE)
        || args
            .get("maxDepth")
            .is_some_and(|v| v.as_f64() != Some(1.0))
    {
        return Err(TRACE_REFUSED);
    }
    let symbol = args
        .get("symbol")
        .and_then(Value::as_str)
        .filter(|v| plain_query(v))
        .ok_or(TRACE_REFUSED)?;
    let path = released_symbol::path_subject(paths, eligible).ok_or(TRACE_REFUSED)?;
    let limit = match args.get("maxResults") {
        None => DEFAULT_MAX_RESULTS,
        Some(v) => v
            .as_f64()
            .filter(|n| (1.0..=MAX_RESULTS as f64).contains(n))
            .map(|n| n.floor() as usize)
            .ok_or(TRACE_REFUSED)?,
    };
    let b = read(path).map_err(|_| TRACE_REFUSED)?;
    if b.len() as u64 > MAX_FILE_BYTES || b.contains(&0) {
        return Err(TRACE_REFUSED);
    }
    let source = std::str::from_utf8(&b).map_err(|_| TRACE_REFUSED)?;
    inspect_owned_parse::once(TRACE_REFUSED, || {
        trace_projection(workspace, path, symbol, source, limit)
    })
}

fn trace_projection(
    workspace: &str,
    path: &str,
    symbol: &str,
    source: &str,
    limit: usize,
) -> Result<Value, &'static str> {
    let mode = if crate::released_read::ordinary_navigation_label(path)
        && !path.split('/').any(|part| part.starts_with('.'))
    {
        ObservationMode::LocalTrace
    } else {
        ObservationMode::Trace
    };
    let InspectedFile {
        declaration,
        locations,
        trace_peers,
        ..
    } = supported_file(source, symbol, mode).ok_or(TRACE_REFUSED)?;
    let test = test_path(path);
    let mut selected = Vec::new();
    let mut direct = Vec::new();
    let mut enclosing = Vec::new();
    for observed in locations.iter().take(limit) {
        let point = observed.point;
        let item = json!({"path":path,"line":point.line,"column":point.column,"language":"rust","test":test,"classification":observed.role.label()});
        if observed.role == Role::Call {
            let previous = trace_peers
                .partition_point(|p| p.start <= point)
                .checked_sub(1)
                .ok_or(TRACE_REFUSED)?;
            let scope = &trace_peers[previous];
            if scope.end <= point {
                return Err(TRACE_REFUSED);
            }
            direct.push(item.clone());
            enclosing.push(json!({"callLine":point.line,"callColumn":point.column,"function":scope.name,"functionLine":scope.start.line}));
        }
        selected.push(item);
    }
    if direct.is_empty() {
        return Err(TRACE_REFUSED);
    }
    let related:Vec<_>=trace_peers.iter()
        .filter(|peer|peer.name!=symbol).take(limit)
        .map(|peer|json!({"path":path,"line":peer.start.line,"name":peer.name,"qualifiedName":peer.name,"kind":"function","reason":"same-definition-file"})).collect();
    let answer = json!({
        "isError":false,
        "content":[{"type":"text","text":"Found direct bare call sites and their containing functions in the granted Rust file. No other files, indirect relationships, or semantic bindings were inspected."}],
        "structuredContent":{
            "ok":true,"workspace":workspace,"action":TRACE,"symbol":symbol,
            "definitions":[definition_row(path,symbol,source,declaration.start,declaration.end)],
            "definitionPaths":[path],"directCallers":direct,"references":selected,"relatedSymbols":related,
            "sameFileCallerFunctions":enclosing,
            "summary":{"definitions":1,"directCalls":direct.len()},
            "recommendedReadOrder":[path],
            "truncated":locations.len()>limit,
            "relatedSymbolsTruncated":trace_peers.len()-1>limit,
            "coverage":"explicitSingleRustFileGrant","syntaxOnly":true,
            "semanticResolution":false,"completeRepositoryEvidence":false,"languageServerAttempted":false,
            "notInspected":["importers","indirectImpact","affectedTests","uiSurfaces","registrationSurfaces","otherFiles"]
        }
    });
    if serde_json::to_vec(&answer)
        .map_err(|_| TRACE_REFUSED)?
        .len()
        > MAX_TRACE_BYTES
    {
        return Err(TRACE_REFUSED);
    }
    Ok(answer)
}

#[cfg(test)]
mod trace_tests {
    use super::*;
    #[test]
    fn traces_same_file_call_anchors_without_promising_uninspected_relationships() {
        let s = concat!(
            "fn target() {}\n",
            "fn x() { target(); }\n",
            "fn v() { let cb = target; }\n"
        );
        let r = trace_projection("owned", "src/lib.rs", "target", s, 1).unwrap();
        let p = &r["structuredContent"];
        assert_eq!(
            p["sameFileCallerFunctions"][0],
            json!({"callLine":2,"callColumn":10,"function":"x","functionLine":2})
        );
        assert_eq!(p["relatedSymbols"][0]["name"], "x");
        assert_eq!(p["truncated"], true);
        for omitted in [
            "importers",
            "affectedTests",
            "indirectImpact",
            "importEdges",
        ] {
            assert!(p.get(omitted).is_none());
        }
        assert_eq!(
            trace_projection("owned", "src/lib.rs", "v", s, 200),
            Err(TRACE_REFUSED)
        );
        assert_eq!(
            trace_projection(
                "owned",
                "src/lib.rs",
                "target",
                "fn target(){} fn caller(){target();}",
                200
            ),
            Err(TRACE_REFUSED)
        );
    }
}
