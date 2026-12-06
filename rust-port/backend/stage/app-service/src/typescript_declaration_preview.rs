//! Strict, local outline for a declaration-only `.d.ts` dialect. This is not a
//! JavaScript/TypeScript parser, resolver or checker. There is no recovery: if
//! any token is outside the dialect, the entire file produces no facts.
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub(crate) const NAME: &str = "relai_preview_typescript_declarations";
pub(crate) const MAX_FILE_BYTES: u64 = 16 * 1024;
const MAX_PATH_BYTES: usize = 240;
const MAX_IDENTIFIER: usize = 64;
const MAX_TOKENS: usize = 1536;
const MAX_DEPTH: usize = 12;
const MAX_DECLARATIONS: usize = 64;
const MAX_REPLY_BYTES: usize = 24 * 1024;
const REFUSED: &str = "Declaration outline denied or complete granted text unavailable.";
const UNSUPPORTED: &str = "This .d.ts file is outside the supported declaration-only dialect.";
const STALE: &str =
    "The file changed. Read the complete granted file before inspecting declarations.";

pub(crate) fn tool() -> Value {
    json!({
        "name":NAME,
        "description":"Outline simple interface, type alias, and ambient const declarations in one exact granted .d.ts file at its current full-file SHA-256. Unsupported forms fail closed. No general TypeScript or JavaScript parsing, code execution, resolution, or source returned.",
        "inputSchema":{"type":"object","additionalProperties":false,"required":["workspace","path","expectedSha256"],
            "properties":{"workspace":{"type":"string"},"path":{"type":"string","minLength":1,"maxLength":MAX_PATH_BYTES},
                "expectedSha256":{"type":"string","pattern":"^[a-f0-9]{64}$"}}},
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
    })
}

fn declaration_path(path: &str) -> bool {
    if path.is_empty()
        || path.len() > MAX_PATH_BYTES
        || path.contains(['\\', ':'])
        || path.chars().any(unsafe_control)
    {
        return false;
    }
    let name = path.to_ascii_lowercase();
    let leaf = name.rsplit('/').next().unwrap_or_default();
    leaf.strip_suffix(".d.ts").is_some_and(|s| !s.is_empty())
        && !name.split('/').any(|part| {
            matches!(
                part,
                "" | "."
                    | ".."
                    | ".git"
                    | ".ssh"
                    | ".aws"
                    | ".azure"
                    | ".kube"
                    | "secret"
                    | "secrets"
                    | "credential"
                    | "credentials"
            )
        })
        && !name.contains("gcloud/credentials")
        && ![
            ".env.",
            ".env-",
            "secret.",
            "secrets.",
            "credential.",
            "credentials.",
        ]
        .iter()
        .any(|prefix| leaf.starts_with(prefix))
}

fn unsafe_control(ch: char) -> bool {
    ch.is_control()
        || matches!(ch,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind<'a> {
    Word(&'a str),
    Literal,
    Punct(u8),
}

#[derive(Clone, Copy)]
struct Token<'a> {
    kind: Kind<'a>,
    start: usize,
    end: usize,
}

type Syntax<T> = Result<T, ()>;

fn word_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b"_$".contains(&b)
}
fn word_continue(b: u8) -> bool {
    word_start(b) || b.is_ascii_digit()
}

fn string_end(bytes: &[u8], start: usize) -> Syntax<usize> {
    let quote = bytes[start];
    let mut i = start + 1;
    while let Some(&b) = bytes.get(i) {
        match b {
            b if b == quote => return Ok(i + 1),
            b'\r' | b'\n' | b'\t' => return Err(()),
            b'\\' => {
                i += 1;
                match *bytes.get(i).ok_or(())? {
                    b'\\' | b'\'' | b'"' | b'n' | b'r' | b't' | b'b' | b'f' | b'v' => {}
                    b'0' if !bytes.get(i + 1).is_some_and(u8::is_ascii_digit) => {}
                    b'x' | b'u' => {
                        let count = if bytes[i] == b'x' { 2 } else { 4 };
                        let escape = bytes.get(i + 1..=i + count).ok_or(())?;
                        if !escape.iter().all(u8::is_ascii_hexdigit) {
                            return Err(());
                        }
                        i += count;
                    }
                    _ => return Err(()),
                }
            }
            _ => {}
        }
        i += 1;
    }
    Err(())
}

fn tokens(text: &str) -> Syntax<Vec<Token<'_>>> {
    if text.len() as u64 > MAX_FILE_BYTES
        || text
            .chars()
            .any(|ch| unsafe_control(ch) && !matches!(ch, '\n' | '\r' | '\t'))
    {
        return Err(());
    }
    let bytes = text.as_bytes();
    if bytes
        .iter()
        .enumerate()
        .any(|(i, &b)| b == b'\r' && bytes.get(i + 1) != Some(&b'\n'))
    {
        return Err(());
    }
    let mut i = 0;
    let mut out = Vec::new();
    while i < bytes.len() {
        let start = i;
        let kind = match bytes[i] {
            b' ' | b'\t' | b'\n' | b'\r' => {
                i += 1;
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2;
                let end = bytes[i..]
                    .windows(2)
                    .position(|window| window == b"*/")
                    .ok_or(())?;
                i += end + 2;
                continue;
            }
            b if word_start(b) => {
                i += 1;
                while bytes.get(i).copied().is_some_and(word_continue) {
                    i += 1;
                }
                if i - start > MAX_IDENTIFIER {
                    return Err(());
                }
                Kind::Word(&text[start..i])
            }
            b'0'..=b'9' => {
                i += 1;
                while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                    i += 1;
                }
                if i - start > 18 || (bytes[start] == b'0' && i - start > 1) {
                    return Err(());
                }
                Kind::Literal
            }
            b'\'' | b'"' => {
                i = string_end(bytes, i)?;
                Kind::Literal
            }
            b if b"{}[]()<>,;:.=?|&".contains(&b) => {
                i += 1;
                Kind::Punct(b)
            }
            _ => return Err(()),
        };
        if out.len() == MAX_TOKENS {
            return Err(());
        }
        out.push(Token {
            kind,
            start,
            end: i,
        });
    }
    Ok(out)
}

fn declaration_identifier(name: &str) -> bool {
    !matches!(
        name,
        "any"
            | "as"
            | "asserts"
            | "async"
            | "await"
            | "bigint"
            | "boolean"
            | "break"
            | "case"
            | "catch"
            | "class"
            | "const"
            | "constructor"
            | "continue"
            | "debugger"
            | "declare"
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
            | "from"
            | "function"
            | "get"
            | "global"
            | "if"
            | "implements"
            | "import"
            | "in"
            | "infer"
            | "instanceof"
            | "interface"
            | "is"
            | "keyof"
            | "let"
            | "module"
            | "namespace"
            | "never"
            | "new"
            | "null"
            | "number"
            | "object"
            | "of"
            | "override"
            | "package"
            | "private"
            | "protected"
            | "public"
            | "readonly"
            | "return"
            | "satisfies"
            | "set"
            | "static"
            | "string"
            | "super"
            | "switch"
            | "symbol"
            | "this"
            | "throw"
            | "true"
            | "try"
            | "type"
            | "typeof"
            | "undefined"
            | "unknown"
            | "using"
            | "var"
            | "void"
            | "while"
            | "with"
            | "yield"
    )
}

fn primitive(name: &str) -> bool {
    matches!(
        name,
        "any"
            | "bigint"
            | "boolean"
            | "never"
            | "number"
            | "object"
            | "string"
            | "symbol"
            | "undefined"
            | "unknown"
            | "void"
            | "null"
            | "true"
            | "false"
    )
}

struct Symbol<'a> {
    name: &'a str,
    kind: &'static str,
    start: usize,
    end: usize,
    name_start: usize,
}

struct Reader<'a> {
    items: Vec<Token<'a>>,
    cursor: usize,
}
impl<'a> Reader<'a> {
    fn peek(&self) -> Option<Kind<'a>> {
        self.items.get(self.cursor).map(|t| t.kind)
    }
    fn step(&mut self) -> Syntax<Token<'a>> {
        let item = *self.items.get(self.cursor).ok_or(())?;
        self.cursor += 1;
        Ok(item)
    }
    fn eat(&mut self, value: Kind<'a>) -> bool {
        if self.peek() == Some(value) {
            self.cursor += 1;
            true
        } else {
            false
        }
    }
    fn p(&mut self, ch: u8) -> Syntax<Token<'a>> {
        let token = self.step()?;
        (token.kind == Kind::Punct(ch)).then_some(token).ok_or(())
    }
    fn identifier(&mut self, allow_property: bool) -> Syntax<(&'a str, usize)> {
        let token = self.step()?;
        if let Kind::Word(name) = token.kind
            && (allow_property || declaration_identifier(name))
        {
            Ok((name, token.start))
        } else {
            Err(())
        }
    }
    fn end(&self) -> Syntax<usize> {
        self.cursor
            .checked_sub(1)
            .and_then(|i| self.items.get(i))
            .map(|t| t.end)
            .ok_or(())
    }

    fn optional_type_parameters(&mut self) -> Syntax<()> {
        if self.eat(Kind::Punct(b'<')) {
            loop {
                self.identifier(false)?;
                if self.eat(Kind::Word("extends")) {
                    self.ty(0)?;
                }
                if self.eat(Kind::Punct(b'=')) {
                    self.ty(0)?;
                }
                if !self.eat(Kind::Punct(b',')) {
                    break;
                }
            }
            self.p(b'>')?;
        }
        Ok(())
    }

    fn named_type(&mut self, depth: usize) -> Syntax<()> {
        if depth > MAX_DEPTH {
            return Err(());
        }
        let (name, _) = self.identifier(true)?;
        if primitive(name) {
            return Ok(());
        }
        if !declaration_identifier(name) {
            return Err(());
        }
        while self.eat(Kind::Punct(b'.')) {
            self.identifier(false)?;
        }
        if self.eat(Kind::Punct(b'<')) {
            loop {
                self.ty(depth + 1)?;
                if !self.eat(Kind::Punct(b',')) {
                    break;
                }
            }
            self.p(b'>')?;
        }
        Ok(())
    }

    fn properties(&mut self, depth: usize) -> Syntax<()> {
        if depth > MAX_DEPTH {
            return Err(());
        }
        self.p(b'{')?;
        while !self.eat(Kind::Punct(b'}')) {
            if self.peek() == Some(Kind::Word("readonly"))
                && self
                    .items
                    .get(self.cursor + 1)
                    .is_some_and(|next| matches!(next.kind, Kind::Word(_)))
            {
                self.step()?;
            }
            self.identifier(true)?;
            self.eat(Kind::Punct(b'?'));
            self.p(b':')?;
            self.ty(depth + 1)?;
            if !self.eat(Kind::Punct(b';')) {
                self.p(b'}')?;
                break;
            }
        }
        Ok(())
    }

    fn primary(&mut self, depth: usize) -> Syntax<()> {
        if depth > MAX_DEPTH {
            return Err(());
        }
        let immutable_array = self.eat(Kind::Word("readonly"));
        match self.peek().ok_or(())? {
            Kind::Literal => {
                self.step()?;
            }
            Kind::Punct(b'{') => self.properties(depth)?,
            Kind::Punct(b'(') => {
                self.step()?;
                self.ty(depth + 1)?;
                self.p(b')')?;
            }
            Kind::Word(_) => self.named_type(depth)?,
            _ => return Err(()),
        }
        let mut array = false;
        while self.eat(Kind::Punct(b'[')) {
            self.p(b']')?;
            array = true;
        }
        if immutable_array && !array {
            return Err(());
        }
        Ok(())
    }

    fn intersection(&mut self, depth: usize) -> Syntax<()> {
        self.primary(depth)?;
        while self.eat(Kind::Punct(b'&')) {
            self.primary(depth)?;
        }
        Ok(())
    }
    fn ty(&mut self, depth: usize) -> Syntax<()> {
        self.intersection(depth)?;
        while self.eat(Kind::Punct(b'|')) {
            self.intersection(depth)?;
        }
        Ok(())
    }

    fn signature(&mut self) -> Syntax<()> {
        self.optional_type_parameters()?;
        self.p(b'(')?;
        if !self.eat(Kind::Punct(b')')) {
            loop {
                self.identifier(false)?;
                self.eat(Kind::Punct(b'?'));
                self.p(b':')?;
                self.ty(0)?;
                if !self.eat(Kind::Punct(b',')) {
                    self.p(b')')?;
                    break;
                }
                if self.eat(Kind::Punct(b')')) {
                    break;
                }
            }
        }
        self.p(b':')?;
        self.ty(0)?;
        self.p(b';')?;
        Ok(())
    }

    fn file(mut self) -> Syntax<(Vec<Symbol<'a>>, usize)> {
        let mut defs = Vec::new();
        let mut omitted_signatures = 0;
        while self.peek().is_some() {
            if self.eat(Kind::Punct(b';')) {
                continue;
            }
            if defs.len() + omitted_signatures == MAX_DECLARATIONS {
                return Err(());
            }
            let exported = self.eat(Kind::Word("export"));
            let ambient = self.eat(Kind::Word("declare"));
            let prefix = self.step()?;
            let (name, name_start) = self.identifier(false)?;
            let (kind, start, end) = match prefix.kind {
                Kind::Word("interface") => {
                    self.optional_type_parameters()?;
                    if self.eat(Kind::Word("extends")) {
                        loop {
                            self.named_type(0)?;
                            if !self.eat(Kind::Punct(b',')) {
                                break;
                            }
                        }
                    }
                    self.properties(0)?;
                    ("interface", prefix.start, self.end()?)
                }
                Kind::Word("type") => {
                    self.optional_type_parameters()?;
                    self.p(b'=')?;
                    self.ty(0)?;
                    ("type", prefix.start, self.p(b';')?.end)
                }
                Kind::Word("const") if exported || ambient => {
                    self.p(b':')?;
                    self.ty(0)?;
                    let end = self.end()?;
                    self.p(b';')?;
                    ("variable", name_start, end)
                }
                Kind::Word("function") if exported || ambient => {
                    // The pinned outline does not report function_signature.
                    // Parse the whole inert signature or refuse this file.
                    self.signature()?;
                    omitted_signatures += 1;
                    continue;
                }
                _ => return Err(()),
            };
            defs.push(Symbol {
                name,
                kind,
                start,
                end,
                name_start,
            });
        }
        Ok((defs, omitted_signatures))
    }
}

fn project(text: &str) -> Result<(Vec<Value>, usize), &'static str> {
    let items = tokens(text).map_err(|()| UNSUPPORTED)?;
    let (records, omitted) = Reader { items, cursor: 0 }
        .file()
        .map_err(|()| UNSUPPORTED)?;
    let mut start_lines = vec![0];
    start_lines.extend(
        text.bytes()
            .enumerate()
            .filter_map(|(i, b)| (b == b'\n').then_some(i + 1)),
    );
    let position = |index: usize| {
        let line = start_lines.partition_point(|&offset| offset <= index);
        (
            line,
            text[start_lines[line - 1]..index].encode_utf16().count() + 1,
        )
    };
    let rows = records.into_iter().map(|record| {
        let (start_line,start_column) = position(record.start);
        let (end_line,end_column) = position(record.end);
        let (name_line,name_column) = position(record.name_start);
        json!({"name":record.name,"qualifiedName":record.name,"kind":record.kind,"startLine":start_line,
            "startColumn":start_column,"endLine":end_line,"endColumn":end_column,"nameLine":name_line,"nameColumn":name_column})
    }).collect();
    Ok((rows, omitted))
}

// Select one closed top-level interface/type from existing declaration-only
// facts. This pure helper does not know about grants, acquire descriptors,
// reuse a preview credential, or return any sibling or source information.
pub(crate) fn local_symbol_row(text: &str, symbol: &str, types_only: bool) -> Option<Value> {
    let (rows, omitted_signatures) = project(text).ok()?;
    let is_type_declaration =
        |row: &Value| matches!(row["kind"].as_str(), Some("interface" | "type"));
    // No uniqueness claim when another declaration category was omitted.
    // On plain .ts, require every parsed declaration to be type-only.
    if omitted_signatures != 0 || (types_only && !rows.iter().all(is_type_declaration)) {
        return None;
    }
    let mut matches = rows.into_iter().filter(|row| row["name"] == symbol);
    let hit = matches.next()?;
    (matches.next().is_none() && hit["qualifiedName"] == symbol && is_type_declaration(&hit))
        .then_some(hit)
}

pub(crate) fn call(
    args: &Map<String, Value>,
    workspace: &str,
    allowed: &BTreeSet<String>,
    read: impl FnOnce(&str) -> Result<Vec<u8>, &'static str>,
) -> Result<Value, &'static str> {
    if args
        .keys()
        .any(|key| !matches!(key.as_str(), "workspace" | "path" | "expectedSha256"))
        || args.get("workspace").and_then(Value::as_str) != Some(workspace)
        || workspace.is_empty()
        || workspace.len() > MAX_PATH_BYTES
        || workspace.chars().any(unsafe_control)
    {
        return Err(REFUSED);
    }
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .filter(|p| allowed.contains(*p) && declaration_path(p))
        .ok_or(REFUSED)?;
    let wanted = args
        .get("expectedSha256")
        .and_then(Value::as_str)
        .filter(|s| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        .ok_or(REFUSED)?;
    let bytes = read(path).map_err(|_| REFUSED)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(REFUSED);
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| REFUSED)?;
    let hash = format!("{:x}", Sha256::digest(&bytes));
    if hash != wanted {
        return Err(STALE);
    }
    let (rows, omitted) = project(text)?;
    let count = rows.len();
    let line_count = usize::from(!text.is_empty()) + bytes.iter().filter(|&&b| b == b'\n').count();
    let response = json!({"content":[{"type":"text","text":"Outline of the supported declaration-only .d.ts dialect. No contents, comments, literals, or type expressions returned."}],
        "isError":false,"structuredContent":{"ok":true,"workspace":workspace,"path":path,"scope":"explicitFileGrant",
            "language":"typescript","dialect":"bounded-dts-declarations","syntaxOnly":true,"resolvedAcrossFiles":false,
            "literalTextReturned":false,"typeExpressionsReturned":false,"bytes":bytes.len(),"lineCount":line_count,"sha256":hash,
            "declarations":rows,"declarationCount":count,"ambientFunctionSignaturesOmitted":omitted}});
    if serde_json::to_vec(&response).map_err(|_| REFUSED)?.len() > MAX_REPLY_BYTES {
        return Err(REFUSED);
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_dialect_exact_labels_and_positions_exclude_nested_or_opaque_text() {
        let source = "/*🦀 HIDDEN*/ export interface Row<T> { readonly field?: T | null; }\r\n\
            export type Label = 'DO_NOT_SHOW';\r\nexport declare const V: Label;\r\n\
            export declare function ignored(id: string): Promise<Row<number>>;";
        let (records, omitted) = project(source).unwrap();
        assert_eq!(omitted, 1);
        assert_eq!(records.len(), 3);
        assert_eq!(records[0]["name"], "Row");
        assert_eq!(records[0]["startColumn"], 22);
        assert_eq!(records[0]["nameColumn"], 32);
        assert_eq!(records[1]["kind"], "type");
        assert_eq!(records[2]["kind"], "variable");
        assert_eq!(records[2]["startColumn"], 22);
        let joined = json!(records).to_string();
        for redacted in ["HIDDEN", "DO_NOT_SHOW", "field", "ignored", "Promise"] {
            assert!(!joined.contains(redacted));
        }
    }

    #[test]
    fn invalid_or_unsupported_tail_discards_every_declaration() {
        for invalid in [
            "const x = 1;",
            "type T = unknown; export const x: string = 'a';",
            "interface T { x:; }",
            "type T = typeof import('other');",
            "type T = A extends B ? C : D;",
            "type T = { [K in string]: string; };",
            "type T = \\fake;",
            "type T = 'unclosed;",
            "type T = string; /* unclosed",
            "declare function test(): string {}",
            "type T = string\rinterface I{}",
            "type T = \u{202e}string;",
        ] {
            assert_eq!(project(invalid).unwrap_err(), UNSUPPORTED, "{invalid}");
        }
        let nesting = format!("type X = {}string{};", "Array<".repeat(20), ">".repeat(20));
        assert_eq!(project(&nesting).unwrap_err(), UNSUPPORTED);
        assert_eq!(
            project(&";".repeat(MAX_TOKENS + 1)).unwrap_err(),
            UNSUPPORTED
        );
        assert_eq!(
            project(&"type X = string;".repeat(MAX_DECLARATIONS + 1)).unwrap_err(),
            UNSUPPORTED
        );
    }

    #[test]
    fn scope_and_expected_hash_checked_before_open_and_stale_never_returns_facts() {
        let allowed = BTreeSet::from([
            "contract.d.ts".into(),
            "view.ts".into(),
            ".AWS/record.d.ts".into(),
        ]);
        let text = "type T = string;";
        let hash = format!("{:x}", Sha256::digest(text.as_bytes()));
        for invalid in [
            "view.ts",
            ".AWS/record.d.ts",
            "./contract.d.ts",
            "other.d.ts",
        ] {
            let input = json!({"workspace":"fixture","path":invalid,"expectedSha256":hash});
            assert_eq!(
                call(input.as_object().unwrap(), "fixture", &allowed, |_| panic!(
                    "denied before open"
                )),
                Err(REFUSED)
            );
        }
        let input = json!({"workspace":"fixture","path":"contract.d.ts","expectedSha256":hash});
        assert_eq!(
            call(input.as_object().unwrap(), "fixture", &allowed, |_| Ok(
                b"type U = string;".to_vec()
            )),
            Err(STALE)
        );
    }
}
