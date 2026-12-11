//! Rel.AI 1.3.0 ordinary-file and directory Read planning and receipts.
//! Callers supply already-admitted exact grants or live held roots. Nothing
//! here grants access to a path, chooses a profile, or admits a resource.
mod directory;
pub use directory::eligible_label as ordinary_navigation_label;
use serde_json::{Map, Value, json};
use crate::file_projection::{self, COMPACT_WRITE_HINT, FileShape, GUIDANCE_LARGE_FILE_BYTES, Guidance};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub const NAME: &str = "relai_read";
const REFUSED: &str = "Read denied or file unavailable.";
#[cfg(target_os = "linux")]
const SCAN_TIMEOUT: &str = "TIMEOUT";
const RANGE_ORDER: &str = "relai_read endLine must be greater than or equal to startLine.";
const MAX_PATHS: usize = 100;
const MAX_PATH_BYTES: usize = 1000;
const MAX_ORDINARY_REQUEST_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_TEXT_PER_CALL: usize = 96 * 1024;
const MAX_STRUCTURED_RESPONSE: usize = 512 * 1024;

/// The stock configured Read default, before the existing total-response
/// budget and any verified bound Work session multiplier apply.
pub const fn configured_default_read_bytes(connector: bool) -> usize {
    if connector { 128 * 1024 } else { 1024 * 1024 }
}

pub(crate) fn tool(connector: bool) -> Value {
    let path = json!({"type":"string","minLength":1,"maxLength":MAX_PATH_BYTES});
    let line = json!({"type":"number","minimum":1,"maximum":10_000_000});
    let mut tool = json!({
        "name":NAME,"title":"Read Local Workspace",
        "description":"Read exact granted text files in order, optionally with inclusive line windows. maxBytes is per file, within the shared read budget. Only the ordinary file form is available; no filesystem root, directory enumeration, artifact, output spill or skill reads.",
        "inputSchema":{"type":"object","additionalProperties":false,"required":["workspace"],
            "anyOf":[{"required":["paths"]},{"required":["ranges"]}],"properties":{
                "workspace":{"type":"string"},
                "paths":{"type":"array","items":path,"minItems":1,"maxItems":MAX_PATHS},
                "ranges":{"type":"array","minItems":1,"maxItems":MAX_PATHS,"items":{
                    "type":"object","required":["path"],"additionalProperties":false,
                    "properties":{"path":path,"startLine":line,"endLine":line},
                }},
                "maxBytes":{"type":"number","minimum":1000,"maximum":MAX_ORDINARY_REQUEST_BYTES},
                "startLine":line,"endLine":line,"guidanceMode":{"type":"string","enum":["full","compact","none"]},
                "asResource":{"type":"boolean","const":false,"description":"Only false is supported for ordinary text reads. Resource links are unavailable."}
            }},
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
    });
    if !connector {
        tool["description"] = json!(
            "Read exact granted text files in order, optionally with inclusive line windows. maxBytes is per file, within the shared read budget. Local paths can include exact files and named directories in request order. Directory items only show ordinary descendant labels from the explicit file grant (optional maxEntries per directory); they do not establish on-disk contents, file type, or readability. Line windows apply only to file items. Directory-only requests cannot use line options. The workspace root is not a directory selector. No direct filesystem, artifact, output spill or skill reads."
        );
        tool["inputSchema"]["properties"]["maxEntries"] = json!({"type":"number","minimum":1,"maximum":20_000,"description":"Only when paths includes a named directory. Limits returned grant labels per directory, not directory traversal."});
    }
    tool
}

pub(super) fn unsafe_label(c: char) -> bool {
    c.is_control()
        || matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
}

pub fn ordinary(path: &str) -> bool {
    if path.is_empty()
        || path.len() > MAX_PATH_BYTES
        || path.contains(['\\', ':'])
        || path.chars().any(unsafe_label)
    {
        return false;
    }
    let lower = path.to_ascii_lowercase();
    let leaf = lower.rsplit('/').next().unwrap_or_default();
    // This file-only front door does not open a path classified as sensitive
    // to determine whether its contents qualify for a released exception.
    !lower.split('/').any(|part| {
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
    }) && !lower.contains("gcloud/credentials")
        && !matches!(
            leaf,
            ".env" | "id_rsa" | "id_ed25519" | ".npmrc" | ".pypirc" | ".netrc" | "kubeconfig"
        )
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
        && ![".pem", ".key", ".p12", ".pfx"]
            .iter()
            .any(|suffix| leaf.ends_with(suffix))
        && !(leaf.ends_with(".json")
            && (leaf.starts_with("firebase-adminsdk") || leaf.starts_with("service-account")))
}

#[derive(Clone, Copy, Default)]
struct Lines {
    start: Option<u64>,
    end: Option<u64>,
}

enum Fault {
    Refused,
    Invalid(String),
    InvalidReadTypes(String),
    InvalidReadBounds(Value),
}

// The tagged ordinary-stdio shape validator reports non-numeric byte budgets
// line endpoints and guidance choices before numeric bounds and range semantics.
// Report only fixed field names and row indices, never values or paths.
fn read_type_issues(
    args: &Map<String, Value>,
    ranges: &[(&str, &Map<String, Value>)],
) -> Vec<String> {
    let mut issues = Vec::new();
    if args.get("maxBytes").is_some_and(|v| !v.is_number()) {
        issues.push("data/maxBytes must be number".to_owned());
    }
    let mut add = |fields: &Map<String, Value>, prefix: &str| {
        for field in ["startLine", "endLine"] {
            if fields.get(field).is_some_and(|v| !v.is_number()) {
                issues.push(format!("{prefix}/{field} must be number"));
            }
        }
    };
    add(args, "data");
    for (index, (_, row)) in ranges.iter().enumerate() {
        add(row, &format!("data/ranges/{index}"));
    }
    if let Some(mode) = args.get("guidanceMode") {
        if !mode.is_string() {
            issues.push("data/guidanceMode must be string".to_owned());
        }
        if !matches!(mode.as_str(), Some("full" | "compact" | "none")) {
            issues.push("data/guidanceMode must be equal to one of the allowed values".to_owned());
        }
    }
    issues
}

// Match the release's repair receipt for numeric schema bounds, without
// exposing alternative operations or fields outside this granted Read surface.
fn read_bound_validation(
    args: &Map<String, Value>,
    ranges: &[(&str, &Map<String, Value>)],
) -> Option<Value> {
    let mut first = None;
    let mut issues = Vec::new();
    if let Some(n) = args.get("maxBytes").and_then(Value::as_f64) {
        let bound = if n < 1000.0 {
            Some(">= 1000".to_owned())
        } else if n > MAX_ORDINARY_REQUEST_BYTES as f64 {
            Some(format!("<= {MAX_ORDINARY_REQUEST_BYTES}"))
        } else {
            None
        };
        if let Some(bound) = bound {
            first = Some("maxBytes".to_owned());
            issues.push(format!("data/maxBytes must be {bound}"));
        }
    }
    let mut add = |fields: &Map<String, Value>, row: Option<usize>| {
        for name in ["startLine", "endLine"] {
            let Some(n) = fields.get(name).and_then(Value::as_f64) else {
                continue;
            };
            let bound = if n < 1.0 {
                ">= 1"
            } else if n > 10_000_000.0 {
                "<= 10000000"
            } else {
                continue;
            };
            if let Some(i) = row {
                first.get_or_insert_with(|| format!("ranges.{i}.{name}"));
                issues.push(format!("data/ranges/{i}/{name} must be {bound}"));
            } else {
                first.get_or_insert_with(|| name.to_owned());
                issues.push(format!("data/{name} must be {bound}"));
            }
        }
    };
    add(args, None);
    for (i, (_, row)) in ranges.iter().enumerate() {
        add(row, Some(i));
    }
    let field = first?;
    let message = issues.join(", ");
    Some(json!({
        "ok":false,"error":format!("Input validation error for relai_read: <root>: {message}."),
        "retryable":true,"errorCode":"INVALID_TOOL_ARGUMENTS",
        "validation":{
            "action":"default","issues":[{"field":field,"action":"default","message":message}],
            "allowedFields":["asResource","endLine","guidanceMode","maxBytes","paths","ranges","startLine","workspace"],
            "requiredFields":[],"maximumBatchSizes":{"paths":MAX_PATHS,"ranges":MAX_PATHS}
        },
        "errorDetails":{
            "retryable":true,"code":"INVALID_TOOL_ARGUMENTS","source":"rel-ai-mcp","operation":"read",
            "requiresUserConfirmation":false,"allowedAlternatives":[
                "Choose fields supported by action default.",
                format!("Split paths into batches of at most {MAX_PATHS}."),
                format!("Split ranges into batches of at most {MAX_PATHS}.")
            ]
        }
    }))
}

fn parse_lines(args: &Map<String, Value>) -> Result<Lines, Fault> {
    fn line(args: &Map<String, Value>, name: &'static str) -> Result<Option<u64>, Fault> {
        let Some(value) = args.get(name) else {
            return Ok(None);
        };
        if !value.is_number() {
            return Err(Fault::Refused);
        }
        let label = if name == "startLine" {
            "relai_read startLine must be a positive integer no greater than 10000000."
        } else {
            "relai_read endLine must be a positive integer no greater than 10000000."
        };
        let n = value
            .as_f64()
            .filter(|v| (1.0..=10_000_000.0).contains(v) && v.fract() == 0.0)
            .ok_or_else(|| Fault::Invalid(label.to_owned()))?;
        Ok(Some(n as u64))
    }
    let start = line(args, "startLine")?;
    let end = line(args, "endLine")?;
    if matches!((start,end),(Some(s),Some(e)) if e<s) {
        return Err(Fault::Invalid(RANGE_ORDER.to_owned()));
    }
    Ok(Lines { start, end })
}

enum Item {
    File(Lines),
    Directory(Value),
    LiveDirectory(usize),
}

struct Planned<'a> {
    requests: Vec<(&'a str, Item)>,
    guidance: Guidance,
    max_each: usize,
    configured_directory_limit: Option<usize>,
}

pub(super) fn range_key(value: &str) -> String {
    let slashes = relai_config_trim(value).replace('\\', "/");
    slashes.strip_prefix("./").unwrap_or(&slashes).to_owned()
}

fn relai_config_trim(value: &str) -> &str {
    value.trim_matches(|c: char| c == '\u{feff}' || (c != '\u{0085}' && c.is_whitespace()))
}

fn workspace_matches(args: &Map<String, Value>, workspace: &str) -> bool {
    args.get("workspace").and_then(Value::as_str) == Some(workspace)
        && !workspace.is_empty()
        && workspace.len() <= MAX_PATH_BYTES
        && !workspace.chars().any(unsafe_label)
}

fn plan<'a>(
    args: &'a Map<String, Value>,
    workspace: &str,
    granted: &BTreeSet<String>,
    connector: bool,
    live_dirs: Option<&BTreeSet<String>>,
    configured: bool,
) -> Result<Planned<'a>, Fault> {
    if args.keys().any(|k| {
        !matches!(
            k.as_str(),
            "workspace"
                | "paths"
                | "ranges"
                | "maxBytes"
                | "startLine"
                | "endLine"
                | "guidanceMode"
                | "asResource"
        ) && !(k == "maxEntries" && (configured || !connector))
    }) || !matches!(args.get("asResource"), None | Some(Value::Bool(false)))
        || !workspace_matches(args, workspace)
    {
        return Err(Fault::Refused);
    }
    let list = |key| {
        args.get(key)
            .map(|v| {
                v.as_array()
                    .filter(|rows| (1..=MAX_PATHS).contains(&rows.len()))
                    .ok_or(Fault::Refused)
            })
            .transpose()
    };
    let source_paths = list("paths")?;
    let source_ranges = list("ranges")?;
    if source_paths.is_none() && source_ranges.is_none() {
        return Err(Fault::Refused);
    }
    let paths = source_paths
        .map(|rows| {
            rows.iter()
                .map(|v| v.as_str().ok_or(Fault::Refused))
                .collect::<Result<Vec<_>, _>>()
        })
        .transpose()?;
    let has_directories = !configured && !connector
        && paths
            .as_ref()
            .is_some_and(|rows| rows.iter().any(|p| !granted.contains(*p)));
    let directory_limit = if configured || has_directories {
        Some(directory::entry_limit(args.get("maxEntries")).ok_or(Fault::Refused)?)
    } else if args.contains_key("maxEntries") {
        // Stock ignores a directory limit for file items. Keep the option
        // inert only when the explicit paths name the entire existing grant
        // exactly once. The earlier path cap and later ordinary-file preflight
        // still apply; no directory or extra file can become a result here.
        let exact = paths.as_ref().is_some_and(|rows| {
            rows.len() == granted.len()
                && rows.iter().copied().collect::<BTreeSet<_>>().len() == rows.len()
        });
        if !exact || directory::entry_limit(args.get("maxEntries")).is_none() {
            return Err(Fault::Refused);
        }
        None
    } else {
        None
    };
    let ordinary_file = |path: &str| {
        if configured {
            // These are selectors only; the configured owner, not this planner,
            // checks each physical path before any file or directory IO.
            return (1..=MAX_PATH_BYTES).contains(&path.encode_utf16().count());
        }
        granted.contains(path)
            && ((ordinary(path) && (!has_directories || directory::eligible_label(path)))
                || (!connector && crate::sources::qualified(path).is_some()))
    };
    let mut directories = BTreeMap::new();
    if let Some(paths) = &paths {
        let mut has_files = false;
        let mut projected_bytes = 0usize;
        for &path in paths {
            if ordinary_file(path) {
                has_files = true;
            } else if let Some(limit) = directory_limit
                && !granted.contains(path)
            {
                // Preflight all paths and the serialized label budget before
                // opening any exact-file descriptor, including repeated items.
                if live_dirs.is_some_and(|dirs| dirs.contains(path)) {
                    continue;
                }
                if !directories.contains_key(path) {
                    let item =
                        directory::project(granted, path, limit).map_err(|_| Fault::Refused)?;
                    let bytes = serde_json::to_vec(&item).map_err(|_| Fault::Refused)?.len();
                    directories.insert(path, (item, bytes));
                }
                projected_bytes += directories[path].1;
                if projected_bytes > MAX_STRUCTURED_RESPONSE {
                    return Err(Fault::Refused);
                }
            } else {
                return Err(Fault::Refused);
            }
        }
        if !has_files
            && ["startLine", "endLine", "ranges"]
                .iter()
                .any(|key| args.contains_key(*key))
        {
            return Err(Fault::Refused);
        }
    }
    let mut ranges = Vec::new();
    if let Some(rows) = source_ranges {
        for row in rows {
            let fields = row.as_object().ok_or(Fault::Refused)?;
            if fields
                .keys()
                .any(|k| !matches!(k.as_str(), "path" | "startLine" | "endLine"))
            {
                return Err(Fault::Refused);
            }
            let p = fields
                .get("path")
                .and_then(Value::as_str)
                .filter(|p| ordinary_file(p))
                .ok_or(Fault::Refused)?;
            ranges.push((p, fields));
        }
    }
    if !connector && !has_directories {
        let issues = read_type_issues(args, &ranges);
        if !issues.is_empty() {
            // Do not publish unsupported alternatives from the release's
            // broader input schema.
            return Err(Fault::InvalidReadTypes(format!(
                "Input validation error: Invalid arguments for tool relai_read: {}",
                issues.join(", ")
            )));
        }
        if let Some(payload) = read_bound_validation(args, &ranges) {
            return Err(Fault::InvalidReadBounds(payload));
        }
    }
    // The full batch is admitted before handling any semantic errors or
    // asking the immutable-grant caller to open a descriptor.
    let mut ordered = Vec::with_capacity(ranges.len());
    for (p, fields) in ranges {
        let lines = parse_lines(fields)?;
        if lines.start.is_none() && lines.end.is_none() {
            return Err(Fault::Invalid(format!(
                "relai_read ranges entry for {p} requires startLine or endLine."
            )));
        }
        ordered.push((p, lines));
    }
    // The release reports the first malformed per-file range before a
    // malformed batch default. All paths were already checked above.
    let default_range = parse_lines(args)?;
    let key = |path: &str| {
        if configured { range_key(path) } else { path.to_owned() }
    };
    let requests: Vec<_> = match paths {
        None => ordered
            .into_iter()
            .map(|(path, lines)| (path, Item::File(lines)))
            .collect(),
        Some(paths) => {
            let overrides = ordered.into_iter().map(|(p, lines)| (key(p), lines))
                .collect::<BTreeMap<_, _>>();
            paths
                .into_iter()
                .map(|p| {
                    let item = match directories.get(p) {
                        Some((item, _)) => Item::Directory(item.clone()),
                        None if !connector && live_dirs.is_some_and(|dirs| dirs.contains(p)) => {
                            Item::LiveDirectory(
                                directory_limit.expect("validated directory options"),
                            )
                        }
                        None => Item::File(*overrides.get(&key(p)).unwrap_or(&default_range)),
                    };
                    (p, item)
                })
                .collect()
        }
    };
    let guidance = match args.get("guidanceMode") {
        None if connector => Guidance::Compact,
        None => Guidance::Full,
        Some(v) if v == "none" => Guidance::None,
        Some(v) if v == "compact" => Guidance::Compact,
        Some(v) if v == "full" => Guidance::Full,
        Some(_) => return Err(Fault::Refused),
    };
    let max = match args.get("maxBytes") {
        Some(v) => v
            .as_f64()
            .filter(|v| (1000.0..=MAX_ORDINARY_REQUEST_BYTES as f64).contains(v))
            .ok_or(Fault::Refused)? as usize,
        None if configured => configured_default_read_bytes(connector),
        None => MAX_TEXT_PER_CALL,
    };
    // Release uses a uniform share of the response's total read budget rather
    // than consuming the whole limit on the first path. The scoped transport's
    // smaller fixed cap does not change that allocation order.
    let total = if configured {
        if connector { 1024 * 1024 } else { 16 * 1024 * 1024 }
    } else { MAX_TEXT_PER_CALL };
    let max_each = max.min((total / requests.len()).max(1000));
    Ok(Planned {
        requests,
        guidance,
        max_each,
        configured_directory_limit: directory_limit.filter(|_| configured),
    })
}

fn add_guidance(item: &mut Value, path: &str, text: &str, mode: Guidance) {
    let shape = (!path.starts_with("source:") && !matches!(mode, Guidance::None))
        .then(|| FileShape::from_text(text));
    add_shape_guidance(item, path, shape, mode);
}

fn add_shape_guidance(item: &mut Value, path: &str, shape: Option<FileShape>, mode: Guidance) {
    if matches!(mode, Guidance::None) {
        return;
    }
    if path.starts_with("source:") {
        file_projection::add_guidance(item, "", None, mode, true);
        return;
    }
    let leaf = path.rsplit('/').next().unwrap_or_default();
    let ext = leaf
        .rfind('.')
        .filter(|&offset| offset > 0)
        .map_or("", |i| &leaf[i..])
        .to_lowercase();
    file_projection::add_guidance(item, &ext, shape, mode, false);
}

fn reply(payload: Value, failed: bool) -> Value {
    let mut text = if failed {
        "Rel.AI operation failed.".to_owned()
    } else {
        "Rel.AI operation succeeded.".to_owned()
    };
    if let Some(alias) = payload["workspace"].as_str() {
        text.push_str(&format!("\nWorkspace: {alias}"));
    }
    if failed {
        if let Some(why) = payload["error"].as_str() {
            if payload["errorCode"] == "INVALID_TOOL_ARGUMENTS" && why.len() > 2400 {
                // This receipt contains fixed ASCII words, endpoint names and
                // bounded row indices, so bytes equal UTF-16 summary units.
                text.push_str(&format!("\nError: {}\n[truncated]", &why[..2400]));
            } else {
                text.push_str(&format!("\nError: {why}"));
            }
        }
    } else if let Some(items) = payload["items"].as_array() {
        if let [item] = items.as_slice()
            && item["coverage"] == "explicitFileGrantLabels"
            && payload["requestedCount"] == 1
            && let (Some(count), Some(path)) = (item["fileCount"].as_u64(), item["path"].as_str())
        {
            return json!({"content":[{"type":"text","text":format!(
                "Returned {count} explicitly granted descendant label(s) for {path}. No filesystem entries were checked; this is not a complete directory listing."
            )}],"structuredContent":payload,"isError":false});
        }
        if items
            .iter()
            .any(|item| item["coverage"] == "explicitFileGrantLabels")
        {
            text.push_str("\nDirectory summaries show only explicitly granted labels, not complete or live directory listings.");
        }
        for item in items.iter().take(2) {
            if let (Some(path), Some(content)) = (item["path"].as_str(), item["content"].as_str())
                && !content.is_empty()
            {
                let mut chars = 0;
                let cut = content.char_indices().find_map(|(i, ch)| {
                    chars += ch.len_utf16();
                    (chars > 1200).then_some(i)
                });
                text.push_str(&format!(
                    "\nRead {path}: {}",
                    cut.map_or(content, |i| &content[..i])
                ));
                if cut.is_some() {
                    text.push_str("\n[truncated]");
                }
            }
        }
    }
    if text.len() > 8192 {
        let marker = "\n[rel-ai-mcp text summary truncated]";
        let mut cut = 8192 - marker.len();
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        // The tagged UTF-8 preview strips a trailing replacement-character
        // run before its byte-limit marker. Only the human preview is clipped;
        // structured file content remains exact.
        let end = text[..cut].trim_end_matches('\u{fffd}').len();
        text.truncate(end);
        text.push_str(marker);
    }
    json!({"content":[{"type":"text","text":text}],"structuredContent":payload,"isError":failed})
}

#[cfg(any(test, target_os = "macos", windows))]
pub(crate) fn call(
    args: &Map<String, Value>,
    workspace: &str,
    granted: &BTreeSet<String>,
    connector: bool,
    read: impl FnMut(&str) -> Result<Vec<u8>, &'static str>,
) -> Result<Value, &'static str> {
    call_with_directories(args, workspace, granted, connector, read, None, |_, _| {
        Err(REFUSED)
    })
}

fn strict_file(
    bytes: &[u8],
    path: &str,
    lines: Lines,
    max: usize,
    guidance: Guidance,
) -> Result<(Value, bool), &'static str> {
    if bytes.len() > MAX_TEXT_PER_CALL {
        return Err("unavailable");
    }
    if bytes.contains(&0) {
        return Err("binary-looking file");
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "unavailable")?;
    let (mut item, _, clipped) = super::render_read_item(
        bytes,
        path,
        lines.start,
        lines.end,
        max,
        super::ReadHint::Public,
    )
    .map_err(|_| "unavailable")?;
    add_guidance(&mut item, path, text, guidance);
    Ok((item, clipped))
}

// Both the installed descriptor entry and the canonical configured dispatcher
// use the same stock text selection, raw SHA and guidance owner.
#[cfg(target_os = "linux")]
fn installed_file(
    bytes: &[u8], path: &str, lines: Lines, max: usize, guidance: Guidance,
) -> Result<(Value, bool), &'static str> {
    let (receipt, text) =
        relai_ordinary_read::render_installed_bytes(bytes, lines.start, lines.end, max)
            .map_err(|e| match e {
                relai_ordinary_read::ReadError::NonText => "binary-looking file",
                _ => "unavailable",
            })?;
    let (mut item, _, clipped) =
        super::read_item_from_receipt(receipt, path, super::ReadHint::Public);
    add_guidance(&mut item, path, &text, guidance);
    Ok((item, clipped))
}

#[cfg(target_os = "linux")]
pub(super) fn call_installed_files(
    args: &Map<String, Value>,
    workspace: &str,
    granted: &BTreeSet<String>,
    mut read: impl FnMut(&str) -> Result<Vec<u8>, &'static str>,
) -> Result<Value, &'static str> {
    call_rendered(
        args, workspace, granted, false, false,
        |p, _| read(p).map(Observed::fixed).map_err(|_| "unavailable"),
        None, |_, _| Err(REFUSED), installed_file,
    )
}

#[cfg(target_os = "linux")]
pub fn check_configured_arguments(
    args: &Map<String, Value>, workspace: &str, connector: bool,
) -> Result<(), &'static str> {
    // Work bookkeeping must never make an otherwise inadmissible Read valid.
    // Reuse the action's own plan validation without opening any file.
    plan(args, workspace, &BTreeSet::new(), connector, None, true)
        .map(|_| ()).map_err(|_| "INVALID_TOOL_ARGUMENTS")
}

// Portable configured consumers supply their existing already-admitted
// bounded bytes; the Linux live root can observe its whole admitted window
// group in one descriptor scan.
#[cfg(target_os = "linux")]
#[allow(dead_code)]
pub(super) fn call_configured(
    args: &Map<String, Value>,
    workspace: &str,
    connector: bool,
    mut observe: impl FnMut(&str, usize) -> Result<Observed, &'static str>,
) -> Result<Value, &'static str> {
    call_rendered(
        args, workspace, &BTreeSet::new(), connector, true,
        |path, options| observe(path, options.directory_limit),
        None, |_, _| Err(REFUSED), installed_file,
    )
}

#[cfg(target_os = "linux")]
pub(super) fn call_configured_streaming<E: AsRef<str>>(
    args: &Map<String, Value>,
    workspace: &str,
    connector: bool,
    observe: impl FnMut(&str, ObservationPlan<'_>) -> Result<Observed, E>,
) -> Result<Value, &'static str> {
    call_rendered(
        args, workspace, &BTreeSet::new(), connector, true, observe,
        None, |_, _| Err(REFUSED), installed_file,
    )
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) struct ObservationPlan<'a> {
    pub(super) directory_limit: usize,
    windows: &'a [Lines],
    max_each: usize,
    guidance: Guidance,
}

#[cfg(target_os = "linux")]
impl ObservationPlan<'_> {
    pub(super) fn observe_stream(
        &self,
        reader: &mut impl std::io::Read,
        bytes: usize,
        label: String,
        deadline: std::time::Instant,
    ) -> Result<Observed, &'static str> {
        let windows: Vec<_> = self
            .windows
            .iter()
            .map(|range| (range.start, range.end))
            .collect();
        let full = matches!(self.guidance, Guidance::Full);
        let measure_shape = full && !label.starts_with("source:");
        let mut shape = FileShape {
            bytes: 0,
            lines: 0,
            markers: 0,
        };
        let mut pending = 0;
        let mut observe = |text: &str| {
            if measure_shape {
                let (lines, markers, next) =
                    file_projection::measure_chunk(text.as_bytes(), pending);
                shape.bytes += text.len() as u64;
                shape.lines += lines;
                shape.markers += markers;
                pending = next;
            }
        };
        let stream = if full {
            relai_ordinary_read::StreamText::OrdinaryFull(&mut observe)
        } else {
            relai_ordinary_read::StreamText::OrdinaryRaw
        };
        let receipts = relai_ordinary_read::render_installed_stream(
            reader,
            bytes,
            &windows,
            self.max_each,
            deadline,
            stream,
        )
        .map_err(|error| match error {
            relai_ordinary_read::ReadError::NonText => "binary-looking file",
            relai_ordinary_read::ReadError::TimedOut => SCAN_TIMEOUT,
            _ => "File unavailable.",
        })?;
        shape.lines += u64::from(shape.bytes > 0);
        Ok(Observed::Streamed {
            label,
            receipts: receipts.into(),
            full_shape: measure_shape.then_some(shape),
        })
    }
}

pub(super) enum Observed {
    File { label: Option<String>, bytes: Vec<u8> },
    #[cfg(target_os = "linux")]
    Directory(Value),
    #[cfg(target_os = "linux")]
    Streamed {
        label: String,
        receipts: VecDeque<relai_ordinary_read::Receipt>,
        full_shape: Option<FileShape>,
    },
}

impl Observed {
    fn fixed(bytes: Vec<u8>) -> Self {
        Self::File { label: None, bytes }
    }
}

pub(crate) fn call_with_directories(
    args: &Map<String, Value>,
    workspace: &str,
    granted: &BTreeSet<String>,
    connector: bool,
    mut read: impl FnMut(&str) -> Result<Vec<u8>, &'static str>,
    live_dirs: Option<&BTreeSet<String>>,
    list: impl FnMut(&str, usize) -> Result<Value, &'static str>,
) -> Result<Value, &'static str> {
    call_rendered(
        args,
        workspace,
        granted,
        connector,
        false,
        |p, _| read(p).map(Observed::fixed).map_err(|_| "unavailable"),
        live_dirs,
        list,
        strict_file,
    )
}

#[allow(clippy::too_many_arguments)]
fn call_rendered<E: AsRef<str>>(
    args: &Map<String, Value>,
    workspace: &str,
    granted: &BTreeSet<String>,
    connector: bool,
    configured: bool,
    mut observe: impl FnMut(&str, ObservationPlan<'_>) -> Result<Observed, E>,
    live_dirs: Option<&BTreeSet<String>>,
    mut list: impl FnMut(&str, usize) -> Result<Value, &'static str>,
    render: impl Fn(&[u8], &str, Lines, usize, Guidance) -> Result<(Value, bool), &'static str>,
) -> Result<Value, &'static str> {
    let Planned {
        requests,
        guidance,
        max_each,
        configured_directory_limit,
    } = match plan(args, workspace, granted, connector, live_dirs, configured) {
        Ok(p) => p,
        Err(Fault::Invalid(msg)) => return Ok(reply(json!({"ok":false,"error":msg}), true)),
        Err(Fault::InvalidReadTypes(text)) => {
            return Ok(json!({"isError":true,"content":[{"type":"text","text":text}]}));
        }
        Err(Fault::InvalidReadBounds(payload)) => return Ok(reply(payload, true)),
        Err(Fault::Refused) => return Err(REFUSED),
    };
    let requested = requests.len();
    let response_limit = if configured { 32 * 1024 * 1024 } else { MAX_STRUCTURED_RESPONSE };
    let mut reads = BTreeMap::new();
    let mut pending = BTreeMap::<&str, VecDeque<Lines>>::new();
    for (p, item) in &requests {
        if let Item::File(lines) = item {
            pending.entry(p).or_default().push_back(*lines);
        }
    }
    let mut items = Vec::new();
    let mut listed = BTreeMap::new();
    let mut directory_bytes = 0usize;
    let mut skipped = Vec::new();
    let mut truncated = false;
    for (path, item) in requests {
        let lines = match item {
            Item::File(lines) => lines,
            Item::LiveDirectory(limit) => {
                match listed.entry(path).or_insert_with(|| list(path, limit)) {
                    Ok(item) => {
                        directory_bytes += serde_json::to_vec(item).map_err(|_| REFUSED)?.len();
                        if directory_bytes > response_limit {
                            return Ok(reply(
                                json!({"ok":false,"workspace":workspace,
                                "error":"Read response exceeds the local byte limit. Use fewer paths or lower maxEntries."}),
                                true,
                            ));
                        }
                        truncated |= item["truncated"] == true;
                        items.push(item.clone());
                    }
                    Err(reason) => skipped.push(json!({"path":path,"reason":reason})),
                }
                continue;
            }
            Item::Directory(item) => {
                truncated |= item["truncated"] == true;
                items.push(item);
                continue;
            }
        };
        let windows = pending.get_mut(path).expect("validated request path");
        let entry = reads.entry(path).or_insert_with(|| {
            observe(path, ObservationPlan {
                directory_limit: configured_directory_limit.unwrap_or(1000),
                windows: windows.make_contiguous(),
                max_each,
                guidance,
            })
        });
        windows.pop_front().expect("validated request window");
        let (result, display) = match entry {
            Ok(Observed::File { label, bytes }) => {
                let label = label.as_deref().unwrap_or(path);
                (render(bytes, label, lines, max_each, guidance), label)
            }
            #[cfg(target_os = "linux")]
            Ok(Observed::Directory(item)) => (Ok((item.clone(), item["truncated"] == true)), path),
            #[cfg(target_os = "linux")]
            Ok(Observed::Streamed {
                label,
                receipts,
                full_shape,
            }) => {
                let receipt = receipts.pop_front().ok_or(REFUSED)?;
                // Compact stock advice sees only the clipped decoded range.
                // Full stock advice uses the shape of the entire source.
                let shape = match guidance {
                    Guidance::Full => *full_shape,
                    Guidance::Compact if !label.starts_with("source:") => {
                        Some(FileShape::from_text(&receipt.content))
                    }
                    _ => None,
                };
                let (mut item, _, cut) =
                    super::read_item_from_receipt(receipt, label, super::ReadHint::Public);
                add_shape_guidance(&mut item, label, shape, guidance);
                (Ok((item, cut)), label.as_str())
            }
            #[cfg(target_os = "linux")]
            Err(reason) if reason.as_ref() == SCAN_TIMEOUT => return Err(SCAN_TIMEOUT),
            Err(reason) => (Err(E::as_ref(&*reason)), path),
        };
        match result {
            Ok((item, clipped)) => {
                if configured {
                    // Bound actual serialized items, including repeated directory
                    // entries and JSON escape growth, before accumulating them.
                    directory_bytes += serde_json::to_vec(&item).map_err(|_| REFUSED)?.len();
                    if directory_bytes > response_limit {
                        return Err("Read response exceeds the local byte limit. Use fewer paths.");
                    }
                }
                items.push(item);
                truncated |= clipped;
            }
            Err(reason) => skipped.push(json!({"path":display,"reason":reason})),
        }
        if windows.is_empty() {
            reads.remove(path);
        }
    }
    let returned = items.len();
    let ok = returned > 0;
    let missing = skipped.len();
    let mut payload = json!({"ok":ok,"workspace":workspace,"items":items,"skipped":skipped,
        "requestedCount":requested,"returnedCount":returned});
    if ok && missing > 0 {
        payload["partial"] = json!(true);
    }
    if truncated {
        payload["truncated"] = json!(true);
    }
    if !ok {
        payload["error"] = json!(format!(
            "None of the requested paths could be read. {missing} path(s) were skipped."
        ));
    }
    if serde_json::to_vec(&payload).map_err(|_| REFUSED)?.len() > response_limit {
        return Ok(reply(
            json!({"ok":false,"workspace":workspace,
            "error":"Read response exceeds the local byte limit. Use fewer paths or lower maxBytes."}),
            true,
        ));
    }
    Ok(reply(payload, !ok))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_as_resource_false_is_only_an_ordinary_read() {
        let grant = BTreeSet::from(["a.txt".into(), ".env".into()]);
        let schema = tool(false);
        let input = &schema["inputSchema"];
        let resource = &input["properties"]["asResource"];
        assert_eq!(resource["type"], "boolean");
        assert_eq!(resource["const"], false);
        assert_eq!(input["required"], json!(["workspace"]));
        for connector in [false, true] {
            for mut args in [
                json!({"workspace":"w","paths":["a.txt"]}),
                json!({"workspace":"w","ranges":[{"path":"a.txt","endLine":1}]}),
            ] {
                let mut reads = 0;
                let mut read = |path: &str| {
                    assert_eq!(path, "a.txt");
                    reads += 1;
                    Ok(b"first\r\nsecond\r\n".to_vec())
                };
                let expected =
                    call(args.as_object().unwrap(), "w", &grant, connector, &mut read).unwrap();
                args["asResource"] = json!(false);
                let actual =
                    call(args.as_object().unwrap(), "w", &grant, connector, &mut read).unwrap();
                assert_eq!(expected, actual);
                assert_eq!(actual["isError"], false);
                assert_eq!(actual["content"][0]["type"], "text");
                assert_eq!(reads, 2);
            }
            for invalid in [
                json!({"workspace":"w","paths":["a.txt"],"asResource":true}),
                json!({"workspace":"w","paths":["a.txt"],"asResource":null}),
                json!({"workspace":"w","paths":["a.txt"],"asResource":"false"}),
                json!({"workspace":"w","paths":["a.txt"],"asResource":0}),
                json!({"workspace":"w","asResource":false}),
                json!({"workspace":"other","paths":["a.txt"],"asResource":false}),
                json!({"workspace":"w","paths":["a.txt",".env"],"asResource":false}),
                json!({"workspace":"w","paths":["a.txt","other.txt"],"asResource":false}),
                json!({"workspace":"w","paths":["a.txt"],"asResource":false,"outputRef":"spill_not_real"}),
            ] {
                assert_eq!(
                    call(
                        invalid.as_object().unwrap(),
                        "w",
                        &grant,
                        connector,
                        |_| panic!("refused before read")
                    ),
                    Err(REFUSED)
                );
            }
        }
    }

    #[test]
    fn directory_schema_is_local_stdio_only() {
        let http = tool(true);
        let mut local = tool(false);
        let entries = local["inputSchema"]["properties"]
            .as_object_mut()
            .unwrap()
            .remove("maxEntries")
            .unwrap();
        assert_eq!(entries["type"], "number");
        assert_eq!(entries["minimum"], 1);
        assert_eq!(entries["maximum"], 20_000);
        assert!(
            http["inputSchema"]["properties"]
                .get("maxEntries")
                .is_none()
        );
        assert!(
            local["description"]
                .as_str()
                .unwrap()
                .contains("named directories")
        );
        assert_eq!(
            http["description"],
            "Read exact granted text files in order, optionally with inclusive line windows. maxBytes is per file, within the shared read budget. Only the ordinary file form is available; no filesystem root, directory enumeration, artifact, output spill or skill reads."
        );
        local["description"] = http["description"].clone();
        assert_eq!(local, http);
    }

    #[test]
    fn all_ranges_and_requests_are_admitted_before_read() {
        let scope = BTreeSet::from(["a.txt".into(), ".env".into()]);
        for invalid in [
            json!({"workspace":"w","paths":["a.txt",".env"]}),
            json!({"workspace":"w","paths":["a.txt","other.txt"]}),
            json!({"workspace":"w","paths":["a.txt"],"ranges":[{"path":"other.txt","endLine":1}]}),
            json!({"workspace":"w","paths":["a.txt"],"root":"/tmp"}),
        ] {
            assert_eq!(
                call(
                    invalid.as_object().unwrap(),
                    "w",
                    &scope,
                    false,
                    |_| panic!("denied before read")
                ),
                Err(REFUSED)
            );
        }
        let inverted = json!({"workspace":"w","paths":["a.txt"],"startLine":8,"endLine":3});
        let e = call(inverted.as_object().unwrap(), "w", &scope, false, |_| {
            panic!("invalid before read")
        })
        .unwrap();
        assert_eq!(
            e["structuredContent"],
            json!({"ok":false,"error":RANGE_ORDER})
        );
    }

    #[test]
    fn reports_endpoint_schema_types_only_after_exact_scope_preflight() {
        let scope = BTreeSet::from(["a.txt".into(), "b.txt".into()]);
        let mut args = json!({
            "workspace":"w","startLine":null,
            "ranges":[{"path":"a.txt","startLine":1.5},{"path":"b.txt","endLine":"2"}]
        });
        let got = call(args.as_object().unwrap(), "w", &scope, false, |_| {
            panic!("typed validation failure must precede reads")
        })
        .unwrap();
        assert_eq!(
            got,
            json!({
                "isError":true,
                "content":[{"type":"text","text":"Input validation error: Invalid arguments for tool relai_read: data/startLine must be number, data/ranges/1/endLine must be number"}]
            })
        );
        args["ranges"][0]["path"] = json!("ungranted.txt");
        assert_eq!(
            call(args.as_object().unwrap(), "w", &scope, false, |_| {
                panic!("scope failure must precede reads")
            }),
            Err(REFUSED)
        );
        // Typed output now includes the guidance enum, in tagged schema order.
        args["ranges"][0]["path"] = json!("a.txt");
        args["guidanceMode"] = json!(null);
        let other = call(args.as_object().unwrap(), "w", &scope, false, |_| {
            panic!("invalid requests must not read")
        })
        .unwrap();
        assert_eq!(
            other,
            json!({
                "isError":true,
                "content":[{"type":"text","text":concat!(
                    "Input validation error: Invalid arguments for tool relai_read: ",
                    "data/startLine must be number, data/ranges/1/endLine must be number, ",
                    "data/guidanceMode must be string, data/guidanceMode must be equal to one of the allowed values"
                )}]
            })
        );
    }

    #[test]
    fn guidance_typo_is_refused_before_read_and_does_not_widen_schema() {
        let grant = BTreeSet::from(["notes/a.txt".into(), ".env.synthetic".into()]);
        let invalid = |mut args: Value, connector| {
            args["guidanceMode"] = json!("compact-typo");
            call(args.as_object().unwrap(), "w", &grant, connector, |_| {
                panic!("invalid guidance must not open a descriptor")
            })
        };
        let response = invalid(
            json!({"workspace":"w","paths":["notes/a.txt"],"maxBytes":999}),
            false,
        )
        .unwrap();
        assert_eq!(
            response,
            json!({
                "isError":true,
                "content":[{"type":"text","text":concat!(
                    "Input validation error: Invalid arguments for tool relai_read: ",
                    "data/guidanceMode must be equal to one of the allowed values"
                )}]
            })
        );
        for (args, connector) in [
            (json!({"workspace":"w","paths":["notes/a.txt"]}), true),
            (json!({"workspace":"w","paths":["notes"]}), false),
            (
                json!({"workspace":"w","paths":["notes/ungranted.txt"]}),
                false,
            ),
            (
                json!({"workspace":"w","paths":["notes/a.txt",".env.synthetic"]}),
                false,
            ),
            (
                json!({"workspace":"w","paths":["notes/a.txt"],"asResource":true}),
                false,
            ),
            (json!({"workspace":"other","paths":["notes/a.txt"]}), false),
        ] {
            assert_eq!(invalid(args, connector), Err(REFUSED));
        }
    }

    #[test]
    fn invalid_byte_budget_has_ordinary_repair_without_access_or_policy_changes() {
        let grant = BTreeSet::from(["a.txt".into(), "b.txt".into()]);
        let args = json!({"workspace":"w","paths":["a.txt","b.txt"],"maxBytes":999,
            "ranges":[{"path":"b.txt","endLine":0}]});
        let no_read = |_: &str| -> Result<Vec<u8>, &'static str> {
            panic!("validation must precede file I/O")
        };
        let local = call(args.as_object().unwrap(), "w", &grant, false, no_read).unwrap();
        assert_eq!(
            local["structuredContent"]["validation"]["issues"][0],
            json!({"field":"maxBytes","action":"default",
                "message":"data/maxBytes must be >= 1000, data/ranges/0/endLine must be >= 1"})
        );
        let connector = call(args.as_object().unwrap(), "w", &grant, true, no_read).unwrap();
        assert!(connector["structuredContent"]["validation"].is_null());
        let mut outside = args;
        outside["paths"][0] = json!("outside.txt");
        assert_eq!(
            call(outside.as_object().unwrap(), "w", &grant, false, no_read),
            Err(REFUSED)
        );
    }

    #[test]
    fn numeric_schema_bounds_report_before_read_only_inside_exact_scope() {
        let grant = BTreeSet::from(["a.txt".into(), "b.txt".into()]);
        let bad = json!({"workspace":"w","paths":["a.txt","b.txt"],"startLine":0,
            "ranges":[{"path":"b.txt","endLine":10000001}]});
        let no_read = |_: &str| -> Result<Vec<u8>, &'static str> {
            panic!("validation must precede file I/O")
        };
        let response = call(bad.as_object().unwrap(), "w", &grant, false, no_read).unwrap();
        let receipt = &response["structuredContent"];
        assert_eq!(receipt["errorCode"], "INVALID_TOOL_ARGUMENTS");
        assert_eq!(
            receipt["validation"]["issues"][0],
            json!({
                "field":"startLine","action":"default",
                "message":"data/startLine must be >= 1, data/ranges/0/endLine must be <= 10000000"
            })
        );
        assert!(
            receipt["validation"]["allowedFields"]
                .as_array()
                .unwrap()
                .iter()
                .all(|field| !matches!(
                    field.as_str(),
                    Some("root" | "skill" | "outputRef" | "work_id")
                ))
        );
        let connector = call(bad.as_object().unwrap(), "w", &grant, true, no_read).unwrap();
        assert!(connector["structuredContent"]["validation"].is_null());
        let mut outside = bad;
        outside["ranges"][0]["path"] = json!("outside.txt");
        assert_eq!(
            call(outside.as_object().unwrap(), "w", &grant, false, no_read),
            Err(REFUSED)
        );
    }

    #[test]
    fn repeats_one_snapshot_and_uses_last_override_for_explicit_paths() {
        let grant = BTreeSet::from(["a.txt".into(), "b.txt".into()]);
        let input = json!({"workspace":"w","paths":["a.txt","b.txt","a.txt"],"startLine":1,"endLine":1,
            "ranges":[{"path":"a.txt","startLine":1},{"path":"a.txt","startLine":2,"endLine":2}],"guidanceMode":"none"});
        let mut reads = 0;
        let observed = call(input.as_object().unwrap(), "w", &grant, false, |p| {
            reads += 1;
            match p {
                "a.txt" => Ok(b"old\r\nsecond\r\n".to_vec()),
                "b.txt" => Err("parent path not disclosed"),
                _ => panic!("scope"),
            }
        })
        .unwrap();
        assert_eq!(reads, 2);
        let value = &observed["structuredContent"];
        assert_eq!(value["partial"], true);
        assert_eq!(value["items"][0], value["items"][1]);
        assert_eq!(value["items"][1]["content"], "second\r\n");
        assert_eq!(
            value["skipped"],
            json!([{"path":"b.txt","reason":"unavailable"}])
        );
        assert!(!observed.to_string().contains("parent path"));
    }

    #[test]
    fn release_guidance_is_only_descriptive_and_transport_defaulted() {
        let grant = BTreeSet::from(["a.ts".into()]);
        let input = json!({"workspace":"w","paths":["a.ts"]});
        let bytes = b"const a=\x60\x24{one}\x24{two}\x24{three}\x24{four}\x60;\n";
        let local = call(input.as_object().unwrap(), "w", &grant, false, |_| {
            Ok(bytes.to_vec())
        })
        .unwrap();
        let connector = call(input.as_object().unwrap(), "w", &grant, true, |_| {
            Ok(bytes.to_vec())
        })
        .unwrap();
        assert_eq!(
            local["structuredContent"]["items"][0]["writeGuidance"]["recommendedMode"],
            "exact-replace"
        );
        assert!(
            connector["structuredContent"]["items"][0]
                .get("writeGuidance")
                .is_none()
        );
        assert!(
            connector["structuredContent"]["items"][0]
                .get("writeHint")
                .is_some()
        );
    }
}

pub(crate) const MAX_CAPPED_RANGE_FILE_BYTES: u64 = 256 * 1024;

fn same_bounded_window(default: Lines, explicit: Lines) -> bool {
    default.end.is_some()
        && default.start.unwrap_or(1) == explicit.start.unwrap_or(1)
        && default.end == explicit.end
}

/// Applies only after the ordinary smaller-file read was unavailable. Accept
/// explicit line windows of one pre-granted file and preserve caller order.
pub(crate) fn capped_ranges(
    args: &Map<String, Value>,
    workspace: &str,
    granted: &BTreeSet<String>,
    observe: impl FnOnce(
        &str,
        &[crate::large_range_scan::Window],
    ) -> Option<crate::large_range_scan::BatchObservation>,
) -> Option<Value> {
    use crate::large_range_scan::{MAX_WINDOW_BATCH_BYTES, MAX_WINDOWS, Window};
    if granted.len() != 1
        || !matches!(
            args.get("guidanceMode").and_then(Value::as_str),
            Some("none" | "compact")
        )
    {
        return None;
    }
    match (args.get("paths"), args.get("ranges")) {
        (Some(Value::Array(p)), None) if p.len() == 1 => {}
        // Both spellings name the same already-granted file. With one
        // explicit range and no competing defaults there is exactly one
        // effective window. The normal planner still verifies both labels
        // and every input field before the existing bounded observation.
        (Some(Value::Array(p)), Some(Value::Array(r)))
            if p.len() == 1
                && r.len() == 1
                && p[0].as_str().is_some()
                && p[0].as_str() == r[0].get("path").and_then(Value::as_str) =>
        {
            // Permit only one completely bounded effective window. A missing
            // start means line one, whether written in the default or override;
            // a missing end still does not bound the default.
            if args.contains_key("startLine") || args.contains_key("endLine") {
                let default = parse_lines(args).ok()?;
                let explicit = parse_lines(r[0].as_object()?).ok()?;
                if !same_bounded_window(default, explicit) {
                    return None;
                }
            }
        }
        (None, Some(Value::Array(r)))
            if (1..=MAX_WINDOWS).contains(&r.len())
                && !args.contains_key("startLine")
                && !args.contains_key("endLine") => {}
        // A client narrowing a receipt can repeat the same finite window at
        // the top level. For one or two ranges, accept only an exact echo of
        // the first window; it never adds a selected range or a descriptor.
        (None, Some(Value::Array(r))) if (1..=2).contains(&r.len()) => {
            let default = parse_lines(args).ok()?;
            let echoed = parse_lines(r[0].as_object()?).ok()?;
            if !same_bounded_window(default, echoed) {
                return None;
            }
        }
        _ => return None,
    }
    let planned = plan(args, workspace, granted, false, None, false).ok()?;
    let compact = matches!(planned.guidance, Guidance::Compact);
    let path = granted.first()?.as_str();
    let bytes = args
        .get("maxBytes")?
        .as_f64()
        .filter(|v| (1000.0..=MAX_WINDOW_BATCH_BYTES as f64).contains(v))? as usize;
    let count = planned.requests.len();
    if bytes.checked_mul(count)? > MAX_WINDOW_BATCH_BYTES {
        return None;
    }
    // Literal ranges retain caller positions, including two navigation hits
    // that resolve to the same window. Echo/default forms remain distinct.
    let allow_repeated = !args.contains_key("paths")
        && !args.contains_key("startLine")
        && !args.contains_key("endLine");
    let mut windows = Vec::with_capacity(count);
    let mut seen = BTreeSet::new();
    let mut lines_requested = 0;
    for (label, item) in planned.requests {
        let Item::File(lines) = item else {
            return None;
        };
        // The tagged bounded-range form defaults an omitted start line
        // to line 1. An omitted end is still open-ended and ineligible.
        let (start, end) = (lines.start.unwrap_or(1), lines.end?);
        if label != path || (!seen.insert((start, end)) && !allow_repeated) {
            return None;
        }
        lines_requested += end.checked_sub(start)? + 1;
        if lines_requested > 256 {
            return None;
        }
        windows.push(Window { start, end, bytes });
    }
    let observed = observe(path, &windows)?;
    if !(MAX_TEXT_PER_CALL as u64 + 1..=MAX_CAPPED_RANGE_FILE_BYTES).contains(&observed.bytes)
        || observed.windows.len() != count
    {
        return None;
    }
    let mut items = Vec::with_capacity(count);
    let mut truncated = false;
    for (window, result) in windows.into_iter().zip(observed.windows) {
        let end_line = window.end.min(observed.lines);
        let mut item = json!({
            "type":"file","path":path,"sha256":observed.sha,"bytes":observed.bytes,"returnedBytes":result.selected.len(),
            "lineCount":observed.lines,"truncated":result.truncated,"content":result.selected,
            "lineRange":{"startLine":window.start,"endLine":if window.start<=end_line {end_line}else{window.start-1},"totalLines":observed.lines}
        });
        // The tagged compact advisory follows from the already-verified
        // whole-file size alone. No full text or interpolation scan is needed.
        if compact && crate::sources::qualified(path).is_some() {
            item["writeHint"] = json!(crate::sources::READ_ONLY);
        } else if compact && observed.bytes >= GUIDANCE_LARGE_FILE_BYTES as u64 {
            item["writeHint"] = json!(COMPACT_WRITE_HINT);
        }
        if result.truncated {
            item["hint"] = json!(format!(
                "Content truncated. Re-call relai_read with startLine/endLine (file has {} lines).",
                observed.lines
            ));
            truncated = true;
        }
        items.push(item);
    }
    let mut payload = json!({"ok":true,"workspace":workspace,"items":items,"skipped":[],"requestedCount":count,"returnedCount":count});
    if truncated {
        payload["truncated"] = json!(true);
    }
    Some(reply(payload, false))
}
