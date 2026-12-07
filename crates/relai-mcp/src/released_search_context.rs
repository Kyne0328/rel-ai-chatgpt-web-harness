//! Released context and bounded automatic navigation for immutable exact file grants on local stdio.
//! No process, graph, hidden workflow, scan or second path lookup.
use crate::{
    released_search::REFUSED,
    search_context_ranges::{fit, windows},
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, io};
pub(crate) const MAX_FILE_BYTES: u64 = 16 * 1024;
const MAX_LINES: usize = 2048;
const MAX_CONTEXT_PATHS: usize = 8;
// Match the existing released compact query ceiling; the file/read cap stays fixed.
const MAX_CONTEXT_BATCH_TERMS: usize = 8;
const MAX_SCOPE_BYTES: u64 = MAX_FILE_BYTES * MAX_CONTEXT_PATHS as u64;
const MAX_REPLY_BYTES: usize = 256 * 1024;
const MAX_FOCUSED_MATCHES: usize = 20;
const MAX_MODERATE_MATCHES: usize = 100;
const MAX_BROAD_PAIR_MATCHES: usize = 200;
const GROUP_FLAGS: [&str; 2] = ["groupByFile", "mergeOverlaps"];
const EMPTY_NEXT: &str =
    "No matches. Try a shorter pattern, ignoreCase:true, or relai_snapshot for the file list.";
const AUTO_NEXT: &str = "Adaptive context is included for prioritized matches. Use relai_read only when a wider range or complete file is needed.";
const OPTIONS: [(&str, usize, usize, usize); 7] = [
    ("maxResults", 1, 1000, 200),
    ("contextBefore", 0, 100, 3),
    ("contextAfter", 0, 100, 3),
    ("maxFiles", 1, 200, 20),
    ("maxRangesPerFile", 1, 100, 20),
    ("maxRangeLines", 1, 1000, 200),
    ("maxBytes", 1000, 393216, 131072),
];

pub(crate) fn tool(mut base: Value, omit_exact_glob: bool) -> Value {
    base["description"] = json!(
        "Literal search of explicitly granted text. Compact mode retains its existing case-sensitive and bounded ASCII ignore-case behavior. Context mode is local stdio only: fixed:true, the exact ordinary file as glob in a sole-file grant, case-sensitive text, grouped ranges. Requires a stable UTF-8 file up to 16 KiB/2048 lines, LF/CRLF, bounded reply; unsupported data is withheld. In explicit context only, ignoreCase:true compares ASCII case after checking that the entire sole ordinary file and literal are ASCII. Returned excerpts keep original case. Does not scan directories, run commands, or use an index."
    );
    if omit_exact_glob {
        let description = base["description"]
            .as_str()
            .expect("known search description");
        base["description"] = json!(description.replace(
            "the exact ordinary file as glob in a sole-file grant, case-sensitive text, grouped ranges",
            "one eligible ordinary sole-file grant, grouped ranges. For case-sensitive text, glob can be omitted or name the exact grant; ignoreCase:true requires that exact glob",
        ).replace(
            "checking that the entire sole ordinary file and literal are ASCII",
            "checking the ASCII literal and the entire exact file. A single pattern on the exact portable grant accepts UTF-8 if its non-ASCII characters remain non-ASCII under lower- and upper-case conversion; folded batches still require an entirely ASCII file",
        ));
    }
    let schema = &mut base["inputSchema"];
    let p = &mut schema["properties"];
    p["mode"]["enum"] = json!(["compact", "context"]);
    for (name, min, max, _) in OPTIONS.into_iter().skip(1) {
        p[name] = json!({"type":"number","minimum":min,"maximum":max});
    }
    p["groupByFile"] = json!({"type":"boolean","const":true});
    p["mergeOverlaps"] = json!({"type":"boolean"});
    schema["if"] = json!({"properties":{"mode":{"const":"context"}}});
    schema["then"] = json!({"required":["glob"],"properties":{"ignoreCase":{
        "type":"boolean","description":"Explicit sole-file context only: ignore ASCII case if the entire exact granted file and query are ASCII."},
        "glob":{"maxLength":256}}});
    schema["else"] = json!({"not":{"anyOf":(["contextBefore","contextAfter","maxFiles","maxRangesPerFile","maxRangeLines","maxBytes","groupByFile","mergeOverlaps"].iter().map(|k|json!({"required":[k]})).collect::<Vec<_>>())}});
    if omit_exact_glob {
        schema["then"]["properties"]["ignoreCase"]["description"] = json!(
            "Explicit sole-file context only: an ASCII query can ignore ASCII case. A single pattern on the exact portable grant permits UTF-8 if its non-ASCII characters remain non-ASCII under case conversion."
        );
        schema["then"]
            .as_object_mut()
            .expect("known context schema")
            .remove("required");
        schema["then"]["allOf"] = json!([{
            "if":{"required":["ignoreCase"],"properties":{"ignoreCase":{"const":true}}},
            "then":{"required":["glob"]}
        }]);
    }
    base
}

/// Match the tagged automatic and context-mode inference on the sole eligible
/// grant without changing its explicit compact/batch or context contracts.
pub(crate) fn single_auto_tool(mut base: Value, exact_context_batch: bool) -> Value {
    let existing = base["inputSchema"].clone();
    let mut props = existing["properties"].clone();
    props["mode"] = json!({"type":"string","enum":["compact","context","auto"]});
    let mut auto_props = props.clone();
    auto_props
        .as_object_mut()
        .expect("known search properties")
        .remove("queries");
    auto_props["mode"] = json!({"type":"string","const":"auto"});
    auto_props["pattern"]["pattern"] = json!(r"^[ -~]+$");
    auto_props["ignoreCase"] = json!({"type":"boolean","const":false});
    auto_props["glob"]["maxLength"] = json!(256);
    let automatic = json!({"type":"object","additionalProperties":false,
        "required":["workspace","pattern","fixed"],"properties":auto_props,
        "allOf":[{"if":{"not":{"required":["mode"]}},
            "then":{"not":{"anyOf": GROUP_FLAGS.iter().copied()
               .chain(OPTIONS.iter().skip(1).map(|(name, ..)|*name))
               .map(|name|json!({"required":[name]})).collect::<Vec<_>>()}}}]});
    let mut inferred_props = props.clone();
    let inferred = inferred_props
        .as_object_mut()
        .expect("known search properties");
    inferred.remove("mode");
    inferred.remove("queries");
    inferred_props["ignoreCase"] = json!({"type":"boolean","const":false});
    inferred_props["glob"]["maxLength"] = json!(256);
    let inferred_context = json!({"type":"object","additionalProperties":false,
        "required":["workspace","pattern","fixed","glob"],"properties":inferred_props,
        "anyOf":GROUP_FLAGS.iter().copied().chain(OPTIONS.iter().skip(1).map(|(name, ..)|*name))
            .map(|name|json!({"required":[name]})).collect::<Vec<_>>()});
    base["inputSchema"] = json!({"type":"object","additionalProperties":false,
        "properties":props,"oneOf":[existing,automatic,inferred_context]});
    if exact_context_batch {
        let fields = base["inputSchema"]["oneOf"][1]["properties"].clone();
        let batch_context = grouped_batch_schema(fields, false);
        let mut batch_default = batch_context.clone();
        batch_default["required"] = json!(["workspace", "action", "fixed", "queries"]);
        batch_default["properties"]["ignoreCase"]["const"] = json!(false);
        batch_default["properties"]
            .as_object_mut()
            .expect("known batch fields")
            .remove("mode");
        batch_default
            .as_object_mut()
            .expect("known batch branch")
            .remove("allOf");
        let mut batch_auto = batch_context.clone();
        batch_auto["properties"]["mode"]["const"] = json!("auto");
        batch_auto["properties"]["ignoreCase"]["const"] = json!(false);
        batch_auto["properties"]["queries"]["items"]["pattern"] = json!(r"^[ -~]+$");
        batch_auto
            .as_object_mut()
            .expect("known batch branch")
            .remove("allOf");
        base["inputSchema"]["oneOf"]
            .as_array_mut()
            .expect("known schema branches")
            .extend([batch_context, batch_auto, batch_default]);
        if let Some(description) = base["description"].as_str() {
            base["description"] = json!(format!(
                "{description} Explicit grouped context accepts one to eight fixed queries with the exact sole portable label. Duplicate literals retain their first occurrence. All queries share one held snapshot and the caller may set smaller shared result and context-byte limits. Explicit mode:auto also supports batches of printable ASCII literals on the exact sole file, using existing focused or moderate context or compact empty results per query. With the sole portable grant and action:text, mode may be omitted for case-sensitive grouped queries; glob can be omitted or name that exact file."
            ));
        }
    }
    if let Some(description) = base["description"].as_str() {
        base["description"] = json!(format!(
            "{description} On one ordinary local file, mode:auto (or omit mode and all context options) searches only the existing grant. Omit glob or use the exact granted label. It returns focused context for 1–20 fully observed printable-ASCII literal matches and compact output for no matches. Use explicit compact/context if results are broader or unsupported. If mode is omitted but context options are supplied, grouped context is selected only with the exact sole granted glob. For 21–100 fully observed hits, use explicit mode:auto, the exact glob, and an integer maxResults from 21 through 100 for moderate context. Neither truncated nor broad populations are supported."
        ));
    }
    base
}

fn grouped_batch_schema(mut fields: Value, pair: bool) -> Value {
    fields
        .as_object_mut()
        .expect("known search fields")
        .remove("pattern");
    fields["mode"] = json!({"type":"string","const":"context"});
    fields["queries"] = json!({"type":"array","minItems":1,"maxItems":MAX_CONTEXT_BATCH_TERMS,
        "items":{"type":"string","minLength":1,"maxLength":1000}});
    fields["action"] = json!({"type":"string","const":"text"});
    fields["maxResults"] = json!({"type":"integer","minimum":1,"maximum":200});
    fields["maxBytes"] = json!({"type":"integer","minimum":1000,"maximum":393216});
    fields["ignoreCase"] = json!({"type":"boolean"});
    if pair {
        fields["glob"]["pattern"] = json!(r"^[A-Za-z0-9_. -]+(/[A-Za-z0-9_. -]+)*$");
        fields["glob"]["description"] =
            json!("The exact portable label of one member of the two-file grant.");
    }
    json!({"type":"object","additionalProperties":false,
        "required":["workspace","action","fixed","mode","glob","queries"],
        "properties":fields,
        "allOf":[{"if":{"required":["ignoreCase"],"properties":{"ignoreCase":{"const":true}}},
            "then":{"properties":{"queries":{"items":{"pattern":r"^[ -~]+$"}}}}}]})
}

pub(crate) fn single_auto_available(path: &str) -> bool {
    path.len() <= 256
        && crate::released_search::literal_file_selector(path)
        && relai_read_action::ordinary_navigation_label(path)
}

pub(crate) fn single_context_omit_available(path: &str) -> bool {
    single_auto_available(path) && crate::released_search_batch::portable(path)
}

/// Compose a separate explicit context branch with the original compact
/// schema unchanged. Compact-batch maxBytes and legacy text constraints retain
/// their own meaning; a context call can never enter the compact queries lane.
pub(crate) fn multi_tool(mut base: Value, exact_pair: bool) -> Value {
    let compact = base["inputSchema"].clone();
    let mut props = compact["properties"].clone();
    props
        .as_object_mut()
        .expect("known compact properties")
        .remove("queries");
    props["action"] = json!({"type":"string","enum":["text"]});
    props["mode"] = json!({"type":"string","const":"context"});
    props["ignoreCase"] = json!({"type":"boolean","const":false});
    props["glob"]["maxLength"] = json!(256);
    props["glob"]["description"] = json!(
        "One exact granted file or a literal grant-relative directory prefix followed by /**, matched only against the stored grant labels."
    );
    for (name, min, max, _) in OPTIONS {
        props[name] = json!({"type":"number","minimum":min,"maximum":max});
    }
    props["groupByFile"] = json!({"type":"boolean","const":true});
    props["mergeOverlaps"] = json!({"type":"boolean"});
    let context = json!({"type":"object","additionalProperties":false,
        "required":["workspace","pattern","fixed","mode"],"properties":props});
    let mut automatic = context.clone();
    automatic["required"] = json!(["workspace", "pattern", "fixed"]);
    automatic["properties"]["mode"] = json!({"type":"string","const":"auto"});
    automatic["properties"]["pattern"]["pattern"] = json!(r"^[ -~]+$");
    // In stock, omitting mode only selects auto when no context options are
    // present. Do not silently make implicit context an auto request.
    automatic["allOf"] = json!([{"if":{"not":{"required":["mode"]}},
        "then":{"not":{"anyOf": GROUP_FLAGS.iter().copied()
           .chain(OPTIONS.iter().skip(1).map(|(name, ..)|*name))
           .map(|name|json!({"required":[name]})).collect::<Vec<_>>()}}}]);
    let mut branches = vec![compact.clone(), context.clone(), automatic];
    if exact_pair {
        let mut folded = context.clone();
        folded["required"] = json!(["workspace", "pattern", "fixed", "mode", "ignoreCase"]);
        folded["properties"]["ignoreCase"] = json!({"type":"boolean","const":true});
        folded["properties"]["pattern"]["pattern"] = json!(r"^[\t -~]+$");
        folded["allOf"] = json!([{
            "if":{"properties":{"pattern":{"pattern":r"\t"}}},
            "then":{"required":["glob"],"properties":{"glob":{"pattern":r"^[A-Za-z0-9_. -]+(/[A-Za-z0-9_. -]+)*/\*\*$"}}}
        }]);
        folded["properties"]["glob"]["pattern"] =
            json!(r"^[A-Za-z0-9_. -]+(/[A-Za-z0-9_. -]+)*(/\*\*)?$");
        folded["properties"]["glob"]["description"] = json!(
            "Optional exact granted file label or literal directory prefix ending in /** that selects exactly one of the two stored labels; omitted selects both."
        );
        branches.push(folded);
        let pair_batch = grouped_batch_schema(context["properties"].clone(), true);
        let mut inferred = context;
        inferred["required"] = json!(["workspace", "pattern", "fixed"]);
        inferred["properties"]
            .as_object_mut()
            .expect("known grouped context properties")
            .remove("mode");
        inferred["properties"]["glob"]["description"] = json!(
            "Optional exact granted file label or literal directory prefix ending in /** that selects exactly one of the two stored labels; omitted selects both."
        );
        inferred["anyOf"] = json!(
            GROUP_FLAGS
                .iter()
                .copied()
                .chain(OPTIONS.iter().skip(1).map(|(name, ..)| *name))
                .map(|name| json!({"required":[name]}))
                .collect::<Vec<_>>()
        );
        let mut inferred_folded = inferred.clone();
        inferred_folded["required"] = json!(["workspace", "pattern", "fixed", "ignoreCase"]);
        inferred_folded["properties"]["ignoreCase"] = json!({"type":"boolean","const":true});
        inferred_folded["properties"]["pattern"]["pattern"] = json!(r"^[ -~]+$");
        inferred_folded["properties"]["glob"]["pattern"] =
            json!(r"^[A-Za-z0-9_. -]+(/[A-Za-z0-9_. -]+)*(/\*\*)?$");
        inferred_folded["properties"]["glob"]["description"] = json!(
            "Optional exact member or strict literal /** folder prefix choosing one held label; omitted selects the exact pair."
        );
        branches.push(inferred);
        let mut folded_auto = branches[2].clone();
        folded_auto["required"] = json!([
            "workspace",
            "pattern",
            "fixed",
            "glob",
            "mode",
            "ignoreCase"
        ]);
        folded_auto["properties"]["ignoreCase"] = json!({"type":"boolean","const":true});
        folded_auto["properties"]["glob"]["pattern"] =
            json!(r"^[A-Za-z0-9_. -]+(/[A-Za-z0-9_. -]+)*$");
        folded_auto["properties"]["glob"]["description"] = json!(
            "One exact member label is required for explicit ASCII case-insensitive automatic context."
        );
        folded_auto
            .as_object_mut()
            .expect("known auto branch")
            .remove("allOf");
        branches.push(inferred_folded);
        branches.push(folded_auto);
        let mut member_default = pair_batch["properties"].clone();
        member_default
            .as_object_mut()
            .expect("known exact member fields")
            .remove("mode");
        member_default["ignoreCase"]["const"] = json!(false);
        member_default["queries"]["items"]["pattern"] = json!(r"^[ -~]+$");
        branches.push(pair_batch);
        branches.push(json!({"type":"object","additionalProperties":false,
            "required":["workspace","action","fixed","glob","queries"],"properties":member_default}));
    }
    let mut combined = compact["properties"].clone();
    for (k, v) in props.as_object().expect("known context properties") {
        if !combined
            .as_object()
            .expect("known compact properties")
            .contains_key(k)
        {
            combined[k] = v.clone();
        }
    }
    combined["mode"] = json!({"type":"string","enum":["compact","context","auto"]});
    combined["glob"]["description"] = json!(
        "Exact granted file. Only in multi-file grouped context, one literal directory prefix followed by /** can filter authorized labels."
    );
    base["inputSchema"] = json!({"type":"object","additionalProperties":false,"required":["workspace","fixed"],
        "properties":combined,"oneOf":branches});
    if let Some(description) = base["description"].as_str() {
        base["description"] = json!(format!(
            "{description} Explicit grouped context (mode:context, fixed:true, one case-sensitive pattern) can search the same 2–8 exact ordinary files. A glob can select one exact granted file or filter the stored labels to descendants of a literal prefix ending in /**. Matched windows, source hashes and output budgets come from those same bounded snapshots, never a repository scan. For one printable ASCII pattern, mode:auto (or omit mode and all context options) ranks grouped context from 1–20 fully observed case-sensitive hits in that same grant; zero hits stays compact. Above 20 or ambiguous results, choose explicit compact/context or narrow the search. Auto never uses a repository index or task ranking."
        ));
    }
    if exact_pair && let Some(description) = base["description"].as_str() {
        let description = description.replace("Above 20 or ambiguous results, choose explicit compact/context or narrow the search.", "Use explicit compact/context or narrow the search when automatic context is unsupported.");
        base["description"] = json!(format!(
            "{description} With exactly two ordinary grants, omitting mode while giving a context option selects the same grouped context; omit glob, use one exact granted label, or use a literal directory prefix ending in /** that selects exactly one of the two stored labels. Explicit mode:context also supports ignoreCase:true when the fixed pattern is printable ASCII and every selected file is entirely ASCII. A single exact member may also contain non-ASCII UTF-8 text whose case mappings stay non-ASCII. It preserves source case and accepts the same strict prefix filter that selects exactly one stored label. With that strict folded folder filter, a nonblank literal may contain a horizontal tab. With a context option, an omitted mode can select ASCII case-insensitive grouped context across the exact pair, one exact member, or one member selected by a strict folder prefix. Inferred folded patterns must be printable ASCII. For one exact member label, explicit mode:auto and ignoreCase:true can also return focused context for up to 20 fully observed ASCII hits, or a compact no-hit response. With exactly two ordinary grants, explicit mode:auto without glob and an integer maxResults from 21 through 100 supports 21–100 fully observed matches in the moderate tier. Request an integer maxResults from 101 through 200 to additionally support up to 200 fully observed matches in the broad tier. A fixed grouped query batch is available for one explicitly named portable member of the pair, using only that file. For case-sensitive printable ASCII queries naming one exact member, omitting mode uses grouped context and does not read the sibling."
        ));
    }
    base
}

pub(crate) fn multi_available(granted: &BTreeSet<String>) -> bool {
    (2..=MAX_CONTEXT_PATHS).contains(&granted.len())
        && granted.iter().all(|p| {
            p.len() <= 256
                && crate::released_search::literal_file_selector(p)
                && relai_read_action::ordinary_navigation_label(p)
        })
}

// This does not parse an OS pathspec. It matches the one released recursive
// prefix spelling common to Git grep and the filesystem fallback. Its input is
// only a selection key; no requested or derived pathname can enter the reader.
fn folder_prefix(selector: &str) -> Option<&str> {
    let prefix = selector.strip_suffix("/**")?;
    (selector.len() <= 256
        && crate::released_search::literal_file_selector(prefix)
        && relai_read_action::ordinary_navigation_label(prefix))
    .then_some(prefix)
}

fn select_labels<'a>(
    granted: &'a BTreeSet<String>,
    selector: Option<&Value>,
) -> Result<Vec<&'a str>, &'static str> {
    let Some(selector) = selector else {
        return Ok(granted.iter().map(String::as_str).collect());
    };
    let selector = selector.as_str().ok_or(REFUSED)?;
    if let Some(exact) = granted.get(selector) {
        return Ok(vec![exact.as_str()]);
    }
    let prefix = folder_prefix(selector).ok_or(REFUSED)?;
    Ok(granted
        .iter()
        .map(String::as_str)
        .filter(|label| within_folder(label, prefix))
        .collect())
}

fn within_folder(label: &str, prefix: &str) -> bool {
    label
        .strip_prefix(prefix)
        .is_some_and(|suffix| suffix.starts_with('/'))
}

fn selects_exact_or_narrow_folder(args: &Map<String, Value>, granted: &BTreeSet<String>) -> bool {
    args.get("glob").is_none_or(|v| {
        v.as_str().is_some_and(|selector| {
            granted.contains(selector)
                || folder_prefix(selector).is_some_and(|prefix| {
                    // Narrow an already-held pair by labels only, never I/O.
                    granted
                        .iter()
                        .filter(|path| within_folder(path, prefix))
                        .count()
                        == 1
                })
        })
    })
}

pub(crate) fn multi_inferred(args: &Map<String, Value>, granted: &BTreeSet<String>) -> bool {
    granted.len() == 2
        && multi_available(granted)
        && inferred_context_request(args)
        && selects_exact_or_narrow_folder(args, granted)
}

pub(crate) fn multi_ascii_context(args: &Map<String, Value>, granted: &BTreeSet<String>) -> bool {
    granted.len() == 2
        && multi_available(granted)
        && args.get("ignoreCase") == Some(&Value::Bool(true))
        && (match args.get("mode").and_then(Value::as_str) {
            Some("context") => selects_exact_or_narrow_folder(args, granted),
            Some("auto") => args
                .get("glob")
                .and_then(Value::as_str)
                .is_some_and(|label| granted.contains(label)),
            None if inferred_context_request(args) => selects_exact_or_narrow_folder(args, granted),
            _ => false,
        })
}

pub(crate) fn call_multiple(
    args: &Map<String, Value>,
    alias: &str,
    granted: &BTreeSet<String>,
    mut read: impl FnMut(&str, &mut u64) -> io::Result<Vec<u8>>,
) -> Result<Value, &'static str> {
    if !multi_available(granted) {
        return Err(REFUSED);
    }
    let selection = select_labels(granted, args.get("glob"))?;
    let automatic = auto_request(args);
    if inferred_context_request(args) && !multi_inferred(args, granted) {
        return Err(REFUSED);
    }
    let ascii_fold = multi_ascii_context(args, granted);
    if args.get("ignoreCase") == Some(&Value::Bool(true)) && !ascii_fold {
        return Err(REFUSED);
    }
    // Both already-selected snapshots must be read completely, with no
    // selector expansion and no partial match population promoted to a tier.
    let extended_auto_allowed = granted.len() == 2
        && args.get("mode").and_then(Value::as_str) == Some("auto")
        && !args.contains_key("glob")
        && extended_auto_limit(args, MAX_BROAD_PAIR_MATCHES);
    let mut remaining = MAX_SCOPE_BYTES;
    let inferred_context = multi_inferred(args, granted);
    let ascii_fold_in_utf8 = ascii_fold
        && args.get("mode").and_then(Value::as_str) == Some("context")
        && args
            .get("glob")
            .and_then(Value::as_str)
            .is_some_and(|label| granted.contains(label));
    call_scoped(
        args,
        alias,
        &selection,
        automatic,
        extended_auto_allowed,
        ascii_fold,
        ascii_fold_in_utf8,
        inferred_context,
        |p| {
            let before = remaining;
            let bytes = read(p, &mut remaining)?;
            if before.checked_sub(remaining) != Some(bytes.len() as u64) {
                return Err(io::Error::other("Invalid bounded read accounting."));
            }
            Ok(bytes)
        },
    )
}

pub(crate) fn auto_request(args: &Map<String, Value>) -> bool {
    match args.get("mode") {
        Some(mode) => mode.as_str() == Some("auto"),
        None => {
            !GROUP_FLAGS.iter().any(|key| args.contains_key(*key))
                && !OPTIONS
                    .iter()
                    .skip(1)
                    .any(|(key, ..)| args.contains_key(*key))
        }
    }
}

pub(crate) fn inferred_context_request(args: &Map<String, Value>) -> bool {
    !args.contains_key("mode") && !auto_request(args)
}

// Tagged searchPlanner pathSearchTokens for the mutually proven printable
// ASCII subset: split at lower/digit-to-upper boundaries, then deduplicate in
// query order. Path labels are already bounded ASCII grant values.
fn rank_tokens(pattern: &str) -> Vec<String> {
    let mut expanded = String::with_capacity(pattern.len());
    let mut previous = b' ';
    for c in pattern.bytes() {
        if (previous.is_ascii_lowercase() || previous.is_ascii_digit()) && c.is_ascii_uppercase() {
            expanded.push(' ');
        }
        expanded.push(char::from(c.to_ascii_lowercase()));
        previous = c;
    }
    let mut unique = BTreeSet::new();
    expanded
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| s.len() >= 2 && unique.insert(*s))
        .map(str::to_owned)
        .collect()
}

fn rank(path: &str, hits: usize, tokens: &[String], combined: &str) -> i32 {
    let path = path.to_ascii_lowercase();
    let normalized: String = path.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let exact = i32::from(!combined.is_empty() && normalized.contains(combined)) * 1000;
    let token_hits = tokens.iter().filter(|t| path.contains(t.as_str())).count() as i32;
    exact + token_hits * 100 + hits.min(20) as i32 * 10
        - path.bytes().filter(|&c| c == b'/').count() as i32
}

fn type_error(field: &str, wanted: &str) -> Value {
    json!({"isError":true,"content":[{"type":"text","text":format!("Input validation error: Invalid arguments for tool relai_search: data/{field} must be {wanted}")}]})
}

pub(crate) fn call(
    args: &Map<String, Value>,
    alias: &str,
    path: &str,
    read: impl FnOnce() -> io::Result<Vec<u8>>,
) -> Result<Value, &'static str> {
    call_one(args, alias, path, single_context_omit_available(path), read)
}

fn call_one(
    args: &Map<String, Value>,
    alias: &str,
    path: &str,
    utf8_single_pattern: bool,
    read: impl FnOnce() -> io::Result<Vec<u8>>,
) -> Result<Value, &'static str> {
    let automatic = auto_request(args);
    if automatic {
        if !single_auto_available(path)
            || args
                .get("glob")
                .is_some_and(|selector| selector.as_str() != Some(path))
        {
            return Err(REFUSED);
        }
    } else {
        let eligible = single_auto_available(path);
        let omitted_exact = !args.contains_key("glob")
            && single_context_omit_available(path)
            && args.get("mode").and_then(Value::as_str) == Some("context")
            && matches!(args.get("ignoreCase"), None | Some(Value::Bool(false)));
        if !(omitted_exact || args.get("glob").and_then(Value::as_str) == Some(path))
            || (inferred_context_request(args) && !eligible)
        {
            return Err(REFUSED);
        }
    }
    let extended_auto_allowed = args.get("mode").and_then(Value::as_str) == Some("auto")
        && args.get("glob").and_then(Value::as_str) == Some(path)
        && extended_auto_limit(args, MAX_MODERATE_MATCHES);
    let ascii_fold = args.get("ignoreCase") == Some(&Value::Bool(true))
        && args.get("mode").and_then(Value::as_str) == Some("context")
        && single_auto_available(path);
    let mut read = Some(read);
    call_scoped(
        args,
        alias,
        &[path],
        automatic,
        extended_auto_allowed,
        ascii_fold,
        ascii_fold && utf8_single_pattern,
        inferred_context_request(args),
        |_| read.take().expect("one admitted exact file")(),
    )
}

pub(crate) fn exact_pair_batch_path<'a>(
    args: &Map<String, Value>,
    granted: &'a BTreeSet<String>,
) -> Option<&'a str> {
    if granted.len() != 2
        || !multi_available(granted)
        || !granted
            .iter()
            .all(|path| crate::released_search_batch::portable(path))
    {
        return None;
    }
    if !args.contains_key("mode") {
        let terms = args.get("queries")?.as_array()?;
        if !(1..=MAX_CONTEXT_BATCH_TERMS).contains(&terms.len())
            || !terms
                .iter()
                .all(|q| q.as_str().is_some_and(|s| context_literal(s, false, true)))
        {
            return None;
        }
    }
    let selector = args.get("glob").and_then(Value::as_str)?;
    let member = granted.get(selector)?;
    (granted
        .iter()
        .filter(|path| path.eq_ignore_ascii_case(selector))
        .count()
        == 1)
        .then_some(member.as_str())
}

pub(crate) fn call_two_query_context(
    args: &Map<String, Value>,
    alias: &str,
    path: &str,
    read: impl FnOnce() -> io::Result<Vec<u8>>,
) -> Result<Value, &'static str> {
    let mode = args.get("mode").and_then(Value::as_str);
    let automatic = mode == Some("auto");
    let default_context = !args.contains_key("mode");
    let exact_or_default = args.get("glob").and_then(Value::as_str) == Some(path)
        || (default_context && !args.contains_key("glob"));

    if !single_context_omit_available(path)
        || !exact_or_default
        || args.get("action").and_then(Value::as_str) != Some("text")
        || (!default_context && !matches!(mode, Some("context" | "auto")))
        || args.contains_key("pattern")
    {
        return Err(REFUSED);
    }
    let fold = args
        .get("ignoreCase")
        .map_or(Some(false), Value::as_bool)
        .ok_or(REFUSED)?;
    if (automatic || default_context) && fold {
        return Err(REFUSED);
    }
    let supplied = args
        .get("queries")
        .and_then(Value::as_array)
        .filter(|terms| (1..=MAX_CONTEXT_BATCH_TERMS).contains(&terms.len()))
        .ok_or(REFUSED)?;
    let mut distinct = BTreeSet::new();
    let mut terms = Vec::with_capacity(supplied.len());
    for raw in supplied {
        let term = raw
            .as_str()
            .filter(|term| context_literal(term, !fold && !automatic, fold || automatic))
            .ok_or(REFUSED)?;
        if distinct.insert(term) {
            terms.push(term);
        }
    }
    let limit = |key: &str, min: usize, default: usize| {
        args.get(key)
            .map_or(Some(default), |v| {
                let actual = usize::try_from(v.as_u64()?).ok()?;
                (min..=default).contains(&actual).then_some(actual)
            })
            .ok_or(REFUSED)
    };
    let max_results = limit("maxResults", 1, 200)?;
    let max_bytes = limit("maxBytes", 1000, 393_216)?;
    let (mut remaining_results, mut remaining_bytes) = (max_results, max_bytes);
    let mut child_args = args.clone();
    child_args.remove("queries");
    // Tagged batch injects a context-byte option into each child, so omitted
    // mode selects grouped context rather than the standalone automatic path.
    if default_context {
        child_args.insert("mode".into(), json!("context"));
    }

    // Same maximum budgets as before, now split independently from smaller
    // request limits per distinct query. A rounded share can exceed the remainder, so the
    // resulting windows are stripped below when either shared budget runs out.
    child_args.insert(
        "maxResults".into(),
        json!(max_results.div_ceil(terms.len())),
    );
    child_args.insert(
        "maxBytes".into(),
        json!(max_bytes.div_ceil(terms.len()).max(1000)),
    );
    let mut snapshot: Option<Vec<u8>> = None;
    let mut read = Some(read);
    let mut results = Vec::with_capacity(terms.len());
    let mut visible = format!(
        "Rel.AI operation succeeded.
Workspace: {alias}"
    );
    let (mut match_count, mut result_count, mut bytes) = (0, 0, 0);
    let mut truncated = false;
    for &term in &terms {
        child_args.insert("pattern".into(), json!(term));
        let result = call_one(&child_args, alias, path, false, || {
            if snapshot.is_none() {
                snapshot = Some(read.take().expect("one existing stable source")()?);
            }
            Ok(snapshot.as_ref().expect("snapshot captured").clone())
        })?;
        let mut sc = result["structuredContent"]
            .as_object()
            .ok_or(REFUSED)?
            .clone();
        let child_matches = sc
            .get_mut("matches")
            .and_then(Value::as_array_mut)
            .ok_or(REFUSED)?;
        let available = remaining_results.min(child_matches.len());
        let trimmed = child_matches.len() > available;
        child_matches.truncate(available);
        remaining_results -= available;
        if trimmed {
            sc.insert("truncated".into(), json!(true));
        }
        let context_bytes = match sc.get("returnedBytes") {
            Some(value) => usize::try_from(value.as_u64().ok_or(REFUSED)?).map_err(|_| REFUSED)?,
            None if automatic
                && sc["effectiveMode"] == "compact"
                && sc["autoTier"] == "empty"
                && sc["matchCount"] == 0 =>
            {
                0
            }
            None => return Err(REFUSED),
        };
        if trimmed || context_bytes > remaining_bytes {
            sc.insert("files".into(), json!([]));
            for key in [
                "returnedBytes",
                "returnedFileCount",
                "returnedRangeCount",
                "contextMatchCount",
            ] {
                sc.insert(key.into(), json!(0));
            }
            sc.insert("contextTruncated".into(), json!(true));
        } else {
            remaining_bytes -= context_bytes;
            bytes += context_bytes;
        }
        match_count += sc["matchCount"].as_u64().ok_or(REFUSED)?;
        truncated |= sc.get("truncated") == Some(&Value::Bool(true))
            || sc.get("contextTruncated") == Some(&Value::Bool(true));
        for hit in sc["matches"].as_array().ok_or(REFUSED)? {
            if result_count < 5 {
                let line = hit["line"].as_u64().ok_or(REFUSED)?;
                let text = hit["text"].as_str().ok_or(REFUSED)?;
                visible.push_str(&format!(
                    "
Match {path}:{line}: {text}"
                ));
            }
            result_count += 1;
        }
        for removed in ["ok", "workspace", "next"] {
            sc.remove(removed);
        }
        results.push(sc);
    }
    let response = json!({"isError":false,"content":[{"type":"text","text":visible}],"structuredContent":{
        "ok":true,"workspace":alias,"queries":terms,"queryCount":terms.len(),"maxBytes":max_bytes,
        "results":results,"matchCount":match_count,"resultCount":result_count,"returnedBytes":bytes,
        "uniqueFileCount":usize::from(result_count != 0),"truncated":truncated,
        "next":"Batched search completed in one call. Read only the most relevant returned ranges or refine the smallest query that still needs more evidence."
    }});
    if serde_json::to_vec(&response).map_err(|_| REFUSED)?.len() > MAX_REPLY_BYTES {
        return Err(REFUSED);
    }
    Ok(response)
}

fn extended_auto_limit(args: &Map<String, Value>, cap: usize) -> bool {
    args.get("maxResults")
        .and_then(Value::as_u64)
        .is_some_and(|limit| (MAX_FOCUSED_MATCHES as u64 + 1..=cap as u64).contains(&limit))
}

// An ASCII literal cannot match across one of these UTF-8 scalars after
// either the Git or fallback case projection if both case mappings stay
// non-ASCII. Reject crossover/expanders (e.g. Kelvin, long s, dotted I,
// ligatures) instead of guessing Unicode folding or changing match offsets.
fn ascii_fold_compatible(text: &str) -> bool {
    text.chars().filter(|c| !c.is_ascii()).all(|c| {
        c.to_lowercase().all(|mapped| !mapped.is_ascii())
            && c.to_uppercase().all(|mapped| !mapped.is_ascii())
    })
}

fn context_literal(s: &str, allow_tab: bool, require_ascii: bool) -> bool {
    !s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
        .is_empty()
        && !s
            .chars()
            .any(|c| c.is_control() && !(allow_tab && c == '\t'))
        && s.encode_utf16().take(1001).count() <= 1000
        && (!require_ascii || s.is_ascii())
}

fn call_scoped(
    args: &Map<String, Value>,
    alias: &str,
    paths: &[&str],
    automatic: bool,
    extended_auto_allowed: bool,
    ascii_fold: bool,
    ascii_fold_in_utf8: bool,
    inferred_context: bool,
    mut read: impl FnMut(&str) -> io::Result<Vec<u8>>,
) -> Result<Value, &'static str> {
    if args.get("workspace").and_then(Value::as_str) != Some(alias)
        || args.get("fixed") != Some(&Value::Bool(true))
        || (!automatic
            && args.get("mode").and_then(Value::as_str) != Some("context")
            && !inferred_context_request(args))
        || args
            .get("action")
            .is_some_and(|v| v.as_str() != Some("text"))
        || args
            .get("ignoreCase")
            .is_some_and(|v| v != &Value::Bool(false) && !(ascii_fold && v == &Value::Bool(true)))
        || args
            .get("groupByFile")
            .is_some_and(|v| v != &Value::Bool(true))
        || args.keys().any(|k| {
            !matches!(
                k.as_str(),
                "workspace"
                    | "glob"
                    | "action"
                    | "mode"
                    | "pattern"
                    | "fixed"
                    | "ignoreCase"
                    | "groupByFile"
                    | "mergeOverlaps"
            ) && !OPTIONS.iter().any(|(field, ..)| k == field)
        })
    {
        return Err(REFUSED);
    }
    // A horizontal tab is literal in fixed grouped context. Omitted mode
    // is allowed here only after the caller validated the already-held labels.
    // Folded prefixes reach this branch only after strict exact-pair
    // selection; a folded sole-file request cannot supply a prefix.
    let folded_folder = ascii_fold
        && !inferred_context
        && paths.len() == 1
        && args
            .get("glob")
            .and_then(Value::as_str)
            .and_then(folder_prefix)
            .is_some();
    let allow_tab = (!ascii_fold || folded_folder)
        && (inferred_context || args.get("mode").and_then(Value::as_str) == Some("context"));
    let pattern = args
        .get("pattern")
        .and_then(Value::as_str)
        .filter(|s| context_literal(s, allow_tab, automatic || ascii_fold))
        .ok_or(REFUSED)?;
    let mut limits = [0; 7];
    for (v, (name, min, max, default)) in limits.iter_mut().zip(OPTIONS) {
        *v = if let Some(raw) = args.get(name) {
            let Some(n) = raw.as_f64() else {
                return Ok(type_error(name, "number"));
            };
            if n < min as f64 || n > max as f64 {
                return Err(REFUSED);
            }
            if name == "maxResults" {
                n.ceil() as usize
            } else {
                n.floor() as usize
            }
        } else if automatic {
            match name {
                "contextAfter" => 5,
                "maxRangeLines" => 80,
                "maxBytes" => 16 * 1024,
                _ => default,
            }
        } else {
            default
        };
    }
    let merge = match args.get("mergeOverlaps") {
        None => true,
        Some(v) => match v.as_bool() {
            Some(v) => v,
            None => return Ok(type_error("mergeOverlaps", "boolean")),
        },
    };
    // Capture and validate every selected descriptor before collecting hits.
    // An unavailable or unsupported member cannot turn into a misleading
    // complete-looking hit list. No file is reopened for range or hash output.
    let data = paths
        .iter()
        .map(|&p| read(p).map_err(|_| REFUSED))
        .collect::<Result<Vec<_>, _>>()?;
    let mut sources = Vec::with_capacity(paths.len());
    for (&path, data) in paths.iter().zip(&data) {
        if data.len() as u64 > MAX_FILE_BYTES
            || (ascii_fold
                && !data.is_ascii()
                && !(ascii_fold_in_utf8
                    && std::str::from_utf8(data).is_ok_and(ascii_fold_compatible)))
            || data.iter().enumerate().any(|(i, &b)| {
                b < 32
                    && !matches!(b, b'\t' | b'\n')
                    && !(b == b'\r' && data.get(i + 1) == Some(&b'\n'))
            })
        {
            return Err(REFUSED);
        }
        let text = std::str::from_utf8(data).map_err(|_| REFUSED)?;
        // from_utf8 already distinguishes valid U+FFFD input from broken encoding.
        let lines = if text.is_empty() {
            Vec::new()
        } else {
            text.split('\n')
                .take(MAX_LINES + 1)
                .map(|line| line.strip_suffix('\r').unwrap_or(line))
                .collect::<Vec<_>>()
        };
        if lines.len() > MAX_LINES {
            return Err(REFUSED);
        }
        sources.push((path, data, lines));
    }
    let max_results = limits[0];
    let mut groups = Vec::new();
    let mut matches = Vec::new();
    let mut truncated = false;
    let mut visible = format!(
        "Rel.AI operation succeeded.
Workspace: {alias}"
    );
    let hit_cap = if automatic && !extended_auto_allowed {
        max_results.min(MAX_FOCUSED_MATCHES)
    } else {
        max_results
    };
    let folded = ascii_fold.then(|| pattern.to_ascii_lowercase());
    for (path, data, lines) in sources {
        let mut hits = Vec::new();
        for (i, &line) in lines.iter().enumerate().filter(|(_, line)| {
            if let Some(needle) = &folded {
                line.to_ascii_lowercase().contains(needle)
            } else {
                line.contains(pattern)
            }
        }) {
            if matches.len() == hit_cap {
                if automatic {
                    // Never infer an automatic tier from a partial population.
                    return Err(REFUSED);
                }
                truncated = true;
                break;
            }
            let mut units = 0;
            let mut clip = line.len();
            for (pos, c) in line.char_indices() {
                if units == 400 {
                    clip = pos;
                    break;
                }
                units += c.len_utf16();
                if units > 400 {
                    return Err(REFUSED);
                }
            }
            let shown = &line[..clip];
            if matches.len() < 5 {
                visible.push_str(&format!(
                    "
Match {path}:{}: {shown}",
                    i + 1
                ));
            }
            hits.push(i);
            matches.push(json!({"path":path,"line":i+1,"text":shown}));
        }
        if !hits.is_empty() {
            groups.push((path, data, lines, hits));
        }
        if truncated {
            break;
        }
    }
    if automatic && matches.is_empty() {
        let mut empty = json!({"ok":true,"workspace":alias,"pattern":pattern,
            "matches":[],"matchCount":0,"truncated":false,"mode":"auto",
            "effectiveMode":"compact","autoTier":"empty","next":EMPTY_NEXT});
        if let Some(glob) = args.get("glob") {
            empty["glob"] = glob.clone();
        }
        return Ok(json!({"content":[{"type":"text","text":visible}],
            "structuredContent":empty,"isError":false}));
    }
    if automatic {
        let tokens = rank_tokens(pattern);
        let combined = tokens.join("");
        // Stock's final tie break is acquisition order. Stable sort preserves
        // the in-grant raw match order, which is not rewritten.
        groups.sort_by_cached_key(|(path, _, _, hits)| {
            std::cmp::Reverse((rank(path, hits.len(), &tokens, &combined), hits.len()))
        });
    }
    let auto_tier = if !automatic || matches.len() <= MAX_FOCUSED_MATCHES {
        "focused"
    } else if matches.len() <= MAX_MODERATE_MATCHES {
        // Moderate shares focused defaults except for files/ranges.
        for (key, i, default) in [("maxFiles", 3, 10), ("maxRangesPerFile", 4, 8)] {
            if !args.contains_key(key) {
                limits[i] = default;
            }
        }
        "moderate"
    } else {
        // Only the explicit exact-pair window can reach this point. The
        // tagged broad tier's tighter defaults do not alter explicit limits.
        for (key, i, default) in [
            ("contextBefore", 1, 2),
            ("contextAfter", 2, 4),
            ("maxFiles", 3, 5),
            ("maxRangesPerFile", 4, 4),
            ("maxRangeLines", 5, 60),
            ("maxBytes", 6, 12 * 1024),
        ] {
            if !args.contains_key(key) {
                limits[i] = default;
            }
        }
        "broad"
    };
    let [
        _,
        before,
        after,
        max_files,
        max_ranges,
        max_range_lines,
        max_bytes,
    ] = limits;
    let mut files = Vec::new();
    let selected_count = groups.len().min(max_files);
    let mut omitted_files = groups.len() - selected_count;
    let mut returned_bytes = 0;
    let mut returned_ranges = 0;
    let mut context_matches = 0;
    let mut omitted_ranges = 0;
    let mut shortened = false;
    for (i, (path, data, lines, hits)) in groups.into_iter().take(selected_count).enumerate() {
        if returned_bytes == max_bytes {
            omitted_files += selected_count - i;
            break;
        }
        let all = windows(
            &hits,
            lines.len() - 1,
            before,
            after,
            max_range_lines,
            merge,
        );
        let mut rows = Vec::new();
        let mut included = BTreeSet::new();
        omitted_ranges += all.len().saturating_sub(max_ranges);
        for w in all.iter().take(max_ranges) {
            if returned_bytes == max_bytes {
                omitted_ranges += 1;
                continue;
            }
            let budget = max_bytes - returned_bytes;
            let (mut row, size, selected, trimmed) = fit(&lines, w, budget);
            let size = if trimmed {
                restore_fitting_literal_suffix(&mut row, &lines, budget, size)
            } else {
                size
            };
            rows.push(row);
            returned_bytes += size;
            included.extend(selected);
            shortened |= trimmed;
        }
        returned_ranges += rows.len();
        context_matches += included.len();
        if !rows.is_empty() {
            files.push(json!({"path":path,"sha256":format!("{:x}",Sha256::digest(data)),"bytes":data.len(),"lineCount":lines.len(),
                "matchCount":hits.len(),"returnedMatchCount":included.len(),"ranges":rows}));
        }
    }
    let next = if matches.is_empty() {
        EMPTY_NEXT
    } else if automatic {
        AUTO_NEXT
    } else {
        "Context is included. Use relai_read only when a wider range or complete file is needed."
    };
    let mut result = json!({"ok":true,"workspace":alias,"pattern":pattern,"matches":matches,
        "matchCount":matches.len()+usize::from(truncated),"truncated":truncated,
        "mode":"context","contextBefore":before,"contextAfter":after,"groupByFile":true,
        "mergeOverlaps":merge,"maxFiles":max_files,"maxRangesPerFile":max_ranges,"maxRangeLines":max_range_lines,
        "returnedFileCount":files.len(),"returnedRangeCount":returned_ranges,"contextMatchCount":context_matches,
        "returnedBytes":returned_bytes,"maxBytes":max_bytes,"omittedFiles":omitted_files,"omittedRanges":omitted_ranges,
        "contextTruncated":shortened||omitted_files!=0||omitted_ranges!=0,"files":files,"next":next});
    if let Some(glob) = args.get("glob") {
        result["glob"] = glob.clone();
    }
    if automatic {
        result["mode"] = json!("auto");
        result["effectiveMode"] = json!("context");
        result["autoTier"] = json!(auto_tier);
        result["selectionStrategy"] = json!("path-and-match-density");
    }
    let response = json!({"content":[{"type":"text","text":visible}],"structuredContent":result,"isError":false});
    if serde_json::to_vec(&response).map_err(|_| REFUSED)?.len() > MAX_REPLY_BYTES {
        return Err(REFUSED);
    }
    Ok(response)
}

/// If fitting collapsed a range to one matching line, stock only strips the
/// U+FFFD suffix when that line itself needs a UTF-8 byte clip. Keep a literal
/// suffix if the complete first line fits the original window budget.
fn restore_fitting_literal_suffix(
    row: &mut Value,
    lines: &[&str],
    budget: usize,
    emitted: usize,
) -> usize {
    let Some(line) = row["startLine"]
        .as_u64()
        .filter(|&start| Some(start) == row["endLine"].as_u64())
        .and_then(|n| n.checked_sub(1))
        .and_then(|n| usize::try_from(n).ok())
        .and_then(|index| lines.get(index).copied())
    else {
        return emitted;
    };
    if emitted < line.len()
        && line.len() <= budget
        && row["content"].as_str() == Some(line.trim_end_matches('\u{fffd}'))
    {
        row["content"] = json!(line);
        row["returnedBytes"] = json!(line.len());
        return line.len();
    }
    emitted
}

#[cfg(test)]
mod tests {
    use super::*;
    fn args() -> Value {
        json!({"action":"text","mode":"context","pattern":"needle","workspace":"w","fixed":true,"glob":"a.txt"})
    }
    fn grant(paths: &[&str]) -> BTreeSet<String> {
        paths.iter().map(|p| (*p).to_owned()).collect()
    }
    fn multi_args() -> Value {
        json!({"workspace":"w","action":"text","mode":"context","fixed":true,"pattern":"mark",
            "contextBefore":1,"contextAfter":1})
    }

    #[test]
    fn explicit_context_accepts_only_horizontal_tab_inside_a_nonblank_literal() {
        assert!(context_literal("build\tsource", true, false));
        assert!(context_literal("\tfinish", true, false));
        assert!(!context_literal("build\tsource", false, false));
        for pattern in [
            "\t",
            " \t ",
            "build\nsource",
            "build\rsource",
            "build\u{0000}source",
            "build\t\u{000b}source",
            "build\u{007f}source",
            "build\u{0085}source",
        ] {
            assert!(!context_literal(pattern, true, false), "{pattern:?}");
        }
    }
    #[test]
    fn valid_replacement_suffix_obeys_real_byte_clipping_not_window_collapse() {
        let mut req = args();
        req["contextBefore"] = json!(0);
        req["contextAfter"] = json!(0);
        req["maxBytes"] = json!(1000);
        let raw = format!("needle \u{fffd}\nneedle {}\n", "x".repeat(1500));
        let result = call(req.as_object().unwrap(), "w", "a.txt", || {
            Ok(raw.into_bytes())
        })
        .unwrap();
        let window = &result["structuredContent"]["files"][0]["ranges"][0];
        assert_eq!(window["content"], "needle \u{fffd}");
        assert_eq!(window["returnedBytes"], 10);
        assert_eq!(window["requestedEndLine"], 2);
        assert_eq!(window["endLine"], 1);
        assert_eq!(result["structuredContent"]["returnedBytes"], 10);

        let prefix = format!("needle {}", "x".repeat(990));
        let raw = format!("{prefix}\u{fffd}tail");
        let result = call(req.as_object().unwrap(), "w", "a.txt", || {
            Ok(raw.into_bytes())
        })
        .unwrap();
        let window = &result["structuredContent"]["files"][0]["ranges"][0];
        assert_eq!(window["content"], prefix);
        assert_eq!(window["returnedBytes"], 997);
        assert_eq!(window["contentTruncated"], true);

        assert_eq!(
            call(req.as_object().unwrap(), "w", "a.txt", || Ok(vec![0xff])),
            Err(REFUSED)
        );
    }

    #[test]
    fn sole_moderate_context_requires_exact_explicit_scope_and_complete_hit_count() {
        let mut req = args();
        req["mode"] = json!("auto");
        req["maxResults"] = json!(21);
        req["mergeOverlaps"] = json!(false);
        let body = b"needle here\r\n".repeat(21);
        let ok = call(req.as_object().unwrap(), "w", "a.txt", || Ok(body.clone())).unwrap();
        let sc = &ok["structuredContent"];
        assert_eq!(sc["autoTier"], "moderate");
        assert_eq!(sc["matchCount"], 21);
        assert_eq!(sc["maxFiles"], 10);
        assert_eq!(sc["maxRangesPerFile"], 8);
        assert_eq!(sc["returnedRangeCount"], 8);
        assert_eq!(sc["omittedRanges"], 13);
        let extra = b"needle here\n".repeat(22);
        assert_eq!(
            call(req.as_object().unwrap(), "w", "a.txt", || Ok(extra)),
            Err(REFUSED)
        );
        req.as_object_mut().unwrap().remove("maxResults");
        assert_eq!(
            call(req.as_object().unwrap(), "w", "a.txt", || Ok(body)),
            Err(REFUSED)
        );
    }

    #[test]
    fn sole_explicit_ascii_context_folds_matches_without_altering_the_source() {
        let mut req = args();
        req["ignoreCase"] = json!(true);
        req["contextBefore"] = json!(0);
        req["contextAfter"] = json!(0);
        let out = call(req.as_object().unwrap(), "w", "a.txt", || {
            Ok(b"NEEDLE Upper\r\nordinary\r\nNeedle Mixed".to_vec())
        })
        .unwrap();
        let v = &out["structuredContent"];
        assert_eq!(v["matchCount"], 2);
        assert_eq!(v["matches"][0]["text"], "NEEDLE Upper");
        assert_eq!(v["files"][0]["ranges"][1]["content"], "Needle Mixed");
        let utf8 = call(req.as_object().unwrap(), "w", "a.txt", || {
            Ok("NEEDLE 雪 café".as_bytes().to_vec())
        })
        .unwrap();
        assert_eq!(
            utf8["structuredContent"]["matches"][0]["text"],
            "NEEDLE 雪 café"
        );
        assert_eq!(
            call(req.as_object().unwrap(), "w", "a.txt", || {
                Ok("NEEDLE 雪 K".as_bytes().to_vec())
            }),
            Err(REFUSED)
        );
        req["mode"] = json!("auto");
        assert_eq!(
            call(req.as_object().unwrap(), "w", "a.txt", || panic!(
                "ignore-case auto cannot read"
            )),
            Err(REFUSED)
        );
    }

    #[test]
    fn grouped_context_uses_one_snapshot_per_granted_file_and_global_order() {
        let scope = grant(&["src/z.txt", "src/a.txt", "src/b.txt"]);
        let mut opened = Vec::new();
        let mut args = multi_args();
        args["maxFiles"] = json!(2);
        let out = call_multiple(args.as_object().unwrap(), "w", &scope, |path, left| {
            opened.push(path.to_owned());
            let source = match path {
                "src/a.txt" => "before\nmark a1\ninside\nmark a2\nafter\n",
                "src/b.txt" => "mark b1\nextra\n",
                "src/z.txt" => "mark z1\n",
                _ => panic!("ungranted path"),
            };
            *left -= source.len() as u64;
            Ok(source.as_bytes().to_vec())
        })
        .unwrap();
        assert_eq!(opened, ["src/a.txt", "src/b.txt", "src/z.txt"]);
        let result = &out["structuredContent"];
        assert!(result.get("glob").is_none());
        assert_eq!(result["matchCount"], 4);
        assert_eq!(result["truncated"], false);
        assert_eq!(result["returnedFileCount"], 2);
        assert_eq!(result["returnedRangeCount"], 2);
        assert_eq!(result["contextMatchCount"], 3);
        assert_eq!(result["omittedFiles"], 1);
        assert_eq!(result["contextTruncated"], true);
        assert_eq!(result["files"][0]["ranges"][0]["matchLines"], json!([2, 4]));
        assert_eq!(
            result["files"][0]["ranges"][0]["content"],
            "before\nmark a1\ninside\nmark a2\nafter"
        );
        assert_eq!(result["files"][1]["path"], "src/b.txt");
        assert_eq!(result["matches"][3]["path"], "src/z.txt");
        assert!(!result.to_string().contains("contexts"));
    }

    #[test]
    fn context_exhaustion_and_match_cap_are_distinct_and_shared() {
        let scope = grant(&["a.txt", "b.txt", "c.txt"]);
        let mut args = multi_args();
        args["maxResults"] = json!(2);
        args["maxBytes"] = json!(1000);
        args["contextBefore"] = json!(0);
        args["contextAfter"] = json!(0);
        let out = call_multiple(args.as_object().unwrap(), "w", &scope, |_, left| {
            let line = "mark".to_owned() + &"a".repeat(1200) + "\n";
            *left -= line.len() as u64;
            Ok(line.into_bytes())
        })
        .unwrap();
        let result = &out["structuredContent"];
        assert_eq!(result["matchCount"], 3);
        assert_eq!(result["matches"].as_array().unwrap().len(), 2);
        assert_eq!(result["truncated"], true);
        assert_eq!(result["returnedBytes"], 1000);
        assert_eq!(result["files"].as_array().unwrap().len(), 1);
        assert_eq!(result["omittedFiles"], 1); // The capped third hit isn't a selected group.
        assert_eq!(result["contextTruncated"], true);
        assert_eq!(result["files"][0]["ranges"][0]["contentTruncated"], true);
    }

    #[test]
    fn exact_selector_and_fail_closed_unsupported_scope() {
        let scope = grant(&["a.txt", "b.txt"]);
        let mut args = multi_args();
        args["glob"] = json!("b.txt");
        let success = call_multiple(args.as_object().unwrap(), "w", &scope, |path, left| {
            assert_eq!(path, "b.txt");
            *left -= 5;
            Ok(b"mark\n".to_vec())
        })
        .unwrap();
        assert_eq!(success["structuredContent"]["glob"], "b.txt");
        assert_eq!(success["structuredContent"]["files"][0]["path"], "b.txt");
        for invalid in [
            ("glob", json!("*.txt")),
            ("glob", json!("missing.txt")),
            ("workspace", json!("other")),
            ("groupByFile", json!(false)),
            ("queries", json!(["mark"])),
            ("maxBytes", json!(999)),
            ("root", json!("/")),
        ] {
            let mut invalid_request = multi_args();
            invalid_request[invalid.0] = invalid.1;
            assert_eq!(
                call_multiple(
                    invalid_request.as_object().unwrap(),
                    "w",
                    &scope,
                    |_, _| panic!("not admitted")
                ),
                Err(REFUSED)
            );
        }
        assert!(!multi_available(&grant(&["a.txt", ".relai/private.txt"])));
        let both = multi_args();
        for bad in [b"wrong\0".as_slice(), b"bad\xff".as_slice()] {
            assert_eq!(
                call_multiple(both.as_object().unwrap(), "w", &scope, |path, left| {
                    let data = if path == "a.txt" {
                        b"mark\n".as_slice()
                    } else {
                        bad
                    };
                    *left -= data.len() as u64;
                    Ok(data.to_vec())
                }),
                Err(REFUSED)
            );
        }
        assert_eq!(
            call_multiple(both.as_object().unwrap(), "w", &scope, |_, _| Ok(
                b"mark\n".to_vec()
            )),
            Err(REFUSED)
        );
    }

    #[test]
    fn literal_folder_filter_reads_only_matching_stored_labels() {
        let scope = grant(&[
            "docs/other.txt",
            "src/a.txt",
            "src/nested/b.txt",
            "src/nested2/c.txt",
            "src-old/d.txt",
        ]);
        for (selector, expected) in [
            (
                "src/**",
                vec!["src/a.txt", "src/nested/b.txt", "src/nested2/c.txt"],
            ),
            ("src/nested/**", vec!["src/nested/b.txt"]),
            ("src/ungranted/**", Vec::new()),
        ] {
            let mut args = multi_args();
            args["glob"] = json!(selector);
            let mut opened = Vec::new();
            let wire = call_multiple(args.as_object().unwrap(), "w", &scope, |p, remain| {
                assert!(expected.contains(&p), "scope crossed: {p}");
                opened.push(p.to_owned());
                *remain -= 5;
                Ok(b"mark\n".to_vec())
            })
            .unwrap();
            let result = &wire["structuredContent"];
            assert_eq!(result["glob"], selector);
            assert_eq!(result["matchCount"], expected.len());
            assert_eq!(result["returnedFileCount"], expected.len());
            assert_eq!(opened, expected);
            assert_eq!(result["truncated"], false);
            assert_eq!(result["contextTruncated"], false);
        }
    }

    #[test]
    fn folder_selector_rejects_other_grammars_and_unsafe_components_before_reads() {
        let scope = grant(&["src/a.txt", "src/b.txt"]);
        let over = "x".repeat(254) + "/**";
        for selector in [
            "**",
            "**/*.txt",
            "src/*",
            "src/**/tail.txt",
            "src/**/",
            "src//**",
            "src/../**",
            "./src/**",
            "src\\**",
            "/src/**",
            "src /.relai/**",
            ".relai/**",
            "nested/.aws/**",
            "src/?.txt/**",
            ":(glob)src/**",
            "src/**\n",
            "src/\u{202e}/**",
            over.as_str(),
        ] {
            let mut args = multi_args();
            args["glob"] = json!(selector);
            assert_eq!(
                call_multiple(args.as_object().unwrap(), "w", &scope, |_, _| panic!(
                    "selector invalid"
                )),
                Err(REFUSED),
                "{selector}"
            );
        }
    }

    #[test]
    fn multi_catalog_adds_one_context_branch_leaving_compact_grammar_byte_equal() {
        let compact = crate::released_search_batch::tool(crate::released_search::tool(), true);
        let actual = multi_tool(compact.clone(), true);
        let schema = &actual["inputSchema"];
        assert_eq!(schema["oneOf"][0], compact["inputSchema"]);
        assert_eq!(schema["oneOf"][1]["properties"]["mode"]["const"], "context");
        assert_eq!(schema["oneOf"][1]["properties"]["fixed"]["const"], true);
        assert_eq!(
            schema["oneOf"][1]["properties"]["groupByFile"]["const"],
            true
        );
        assert!(schema["oneOf"][1]["properties"].get("queries").is_none());
    }

    #[test]
    fn exact_pair_infers_the_existing_context_transition_only() {
        let pair = grant(&["a.txt", "b.txt"]);
        let explicit = multi_args();
        let mut inferred = explicit.clone();
        inferred.as_object_mut().unwrap().remove("mode");
        let read = |_: &str, left: &mut u64| {
            let result = b"before\nmark\nafter".to_vec();
            *left -= result.len() as u64;
            Ok(result)
        };
        let reply = |args: &Value| call_multiple(args.as_object().unwrap(), "w", &pair, read);
        assert_eq!(reply(&inferred).unwrap(), reply(&explicit).unwrap());
        assert!(multi_inferred(inferred.as_object().unwrap(), &pair));
        for glob in ["b.txt/**", "*", "c.txt", "B.TXT"] {
            inferred["glob"] = json!(glob);
            assert_eq!(
                call_multiple(inferred.as_object().unwrap(), "w", &pair, |_, _| panic!(
                    "unsupported inferred selector opened a file"
                )),
                Err(REFUSED)
            );
        }
        assert!(!multi_inferred(explicit.as_object().unwrap(), &pair));
    }

    #[test]
    fn exact_pair_folds_only_confirmed_selected_ascii_snapshots() {
        let pair = grant(&["src/a.txt", "src/b.txt"]);
        let mut req = multi_args();
        req["ignoreCase"] = json!(true);
        let mut opened = Vec::new();
        let mut read = |p: &str, left: &mut u64| {
            let bytes = if p == "src/a.txt" {
                b"MARK\r\n".to_vec()
            } else {
                b"mArK\n".to_vec()
            };
            opened.push(p.to_owned());
            *left -= bytes.len() as u64;
            Ok(bytes)
        };
        let out = call_multiple(req.as_object().unwrap(), "w", &pair, &mut read).unwrap();
        assert_eq!(out["structuredContent"]["matches"][0]["text"], "MARK");
        assert_eq!(out["structuredContent"]["matches"][1]["text"], "mArK");
        req["glob"] = json!("src/b.txt");
        let out = call_multiple(req.as_object().unwrap(), "w", &pair, &mut read).unwrap();
        assert_eq!(out["structuredContent"]["matches"][0]["text"], "mArK");
        assert_eq!(opened, ["src/a.txt", "src/b.txt", "src/b.txt"]);
        req["glob"] = json!("src/**");
        assert_eq!(
            call_multiple(req.as_object().unwrap(), "w", &pair, |_, _| panic!(
                "prefix not admitted"
            )),
            Err(REFUSED)
        );
        req.as_object_mut().unwrap().remove("glob");
        assert_eq!(
            call_multiple(req.as_object().unwrap(), "w", &pair, |p, left| {
                let source = if p == "src/a.txt" { "MARK" } else { "mark é" };
                *left -= source.len() as u64;
                Ok(source.as_bytes().to_vec())
            }),
            Err(REFUSED)
        );
    }

    #[test]
    fn exact_pair_moderate_requires_complete_population_and_explicit_limit() {
        let pair = grant(&["a.txt", "b.txt"]);
        let mut req =
            json!({"workspace":"w","pattern":"mark","fixed":true,"mode":"auto","maxResults":21});
        let run = |q: &Value| {
            call_multiple(q.as_object().unwrap(), "w", &pair, |p, left| {
                let data = b"mark\n".repeat(if p == "a.txt" { 10 } else { 11 });
                *left -= data.len() as u64;
                Ok(data)
            })
        };
        let result = run(&req).unwrap();
        let sc = &result["structuredContent"];
        assert_eq!(sc["autoTier"], "moderate");
        assert_eq!(sc["matchCount"], 21);
        assert_eq!(sc["returnedFileCount"], 2);
        assert_eq!(sc["truncated"], false);
        req["maxResults"] = json!(20);
        assert_eq!(run(&req), Err(REFUSED));
        req["maxResults"] = json!(21);
        req.as_object_mut().unwrap().remove("mode");
        assert_eq!(run(&req), Err(REFUSED));
    }

    #[test]
    fn exact_pair_broad_uses_tagged_default_windows_without_promoting_incomplete_counts() {
        let pair = grant(&["a.txt", "b.txt"]);
        let mut req =
            json!({"workspace":"w","pattern":"mark","fixed":true,"mode":"auto","maxResults":101});
        let run = |q: &Value| {
            call_multiple(q.as_object().unwrap(), "w", &pair, |p, left| {
                let data = b"mark\n".repeat(if p == "a.txt" { 50 } else { 51 });
                *left -= data.len() as u64;
                Ok(data)
            })
        };
        let result = run(&req).unwrap();
        let sc = &result["structuredContent"];
        assert_eq!(sc["autoTier"], "broad");
        assert_eq!(sc["matchCount"], 101);
        assert_eq!(sc["contextBefore"], 2);
        assert_eq!(sc["contextAfter"], 4);
        assert_eq!(sc["maxRangesPerFile"], 4);
        assert_eq!(sc["maxRangeLines"], 60);
        assert_eq!(sc["maxBytes"], 12 * 1024);
        assert_eq!(sc["truncated"], false);
        req["maxResults"] = json!(100);
        assert_eq!(run(&req), Err(REFUSED));
    }

    #[test]
    fn one_owned_snapshot_feeds_match_and_excerpt() {
        let v = call(args().as_object().unwrap(), "w", "a.txt", || {
            Ok(b"first\r\nneedle!".to_vec())
        })
        .unwrap();
        let x = &v["structuredContent"];
        assert_eq!(
            x["matches"][0],
            json!({"path":"a.txt","line":2,"text":"needle!"})
        );
        assert_eq!(x["files"][0]["ranges"][0]["content"], "first\nneedle!");
        assert_eq!(
            x["files"][0]["sha256"],
            format!("{:x}", Sha256::digest(b"first\r\nneedle!"))
        );
    }
    #[test]
    fn refuse_invalid_scope_or_pattern_before_read() {
        for (key, value) in [
            ("glob", json!("b.txt")),
            ("ignoreCase", json!("true")),
            ("workspace", json!("other")),
            ("pattern", json!(" \u{feff} ")),
            ("root", json!("/tmp")),
            ("maxRangeLines", json!(1001)),
        ] {
            let mut a = args();
            a[key] = value;
            assert_eq!(
                call(a.as_object().unwrap(), "w", "a.txt", || panic!(
                    "invalid request read bytes"
                )),
                Err(REFUSED)
            );
        }
        let mut a = args();
        a["contextAfter"] = json!("3");
        assert_eq!(
            call(a.as_object().unwrap(), "w", "a.txt", || panic!(
                "invalid type read bytes"
            )),
            Ok(type_error("contextAfter", "number"))
        );
    }
}
