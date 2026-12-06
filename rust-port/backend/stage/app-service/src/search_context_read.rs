//! Literal contextual search on explicitly selected exact ReadGrant members.
//! Match locations, text and digest for each file share one validated descriptor
//! read; this is not an atomic multi-file snapshot or a workspace search.
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub(crate) const NAME: &str = "relai_preview_search_context";
const REFUSED: &str = "Context search denied or selected file evidence unavailable.";
const MAX_FILES: usize = 4;
const MAX_FILE_BYTES: usize = 16 * 1024;
const MAX_INPUT_BYTES: usize = 48 * 1024;
const MAX_LINES: usize = 2048;
const MAX_PATH_BYTES: usize = 240;
const MAX_PATTERN_BYTES: usize = 240;
const MAX_CONTEXT_LINES: usize = 8;
const MAX_MATCHES: usize = 32;
const MAX_RANGES: usize = 8;
const MAX_RANGE_LINES: usize = 48;
const MAX_CONTEXT_BYTES: usize = 16 * 1024;
const MAX_RESPONSE_BYTES: usize = 48 * 1024;

const OPTIONS: &[(&str, usize, usize, usize)] = &[
    ("contextBefore", 0, MAX_CONTEXT_LINES, 3),
    ("contextAfter", 0, MAX_CONTEXT_LINES, 3),
    ("maxResults", 1, MAX_MATCHES, 24),
    ("maxFiles", 1, MAX_FILES, MAX_FILES),
    ("maxRangesPerFile", 1, MAX_RANGES, MAX_RANGES),
    ("maxRangeLines", 1, MAX_RANGE_LINES, 24),
    ("maxBytes", 1000, MAX_CONTEXT_BYTES, 8192),
];

pub(crate) fn tool() -> Value {
    let mut properties = json!({
        "workspace":{"type":"string"},
        "paths":{"type":"array","minItems":1,"maxItems":MAX_FILES,"uniqueItems":true,
            "items":{"type":"string","maxLength":MAX_PATH_BYTES}},
        "pattern":{"type":"string","minLength":1,"maxLength":MAX_PATTERN_BYTES},
        "mergeOverlaps":{"type":"boolean","default":true}
    });
    for (name, min, max, default) in OPTIONS {
        properties[name] = json!({"type":"integer","minimum":min,"maximum":max,"default":default});
    }
    json!({
        "name":NAME,
        "description":"Find literal case-sensitive matches and bounded surrounding lines in one to four explicitly selected granted text files. No directory scan, regex, command, or query expansion.",
        "inputSchema":{"type":"object","required":["workspace","paths","pattern"],
            "additionalProperties":false,"properties":properties},
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
    })
}

struct Limits {
    before: usize,
    after: usize,
    matches: usize,
    files: usize,
    ranges: usize,
    range_lines: usize,
    bytes: usize,
    merge: bool,
}
impl Limits {
    fn parse(args: &Map<String, Value>) -> Option<Self> {
        let mut limits = [0; 7];
        for (slot, (name, min, max, default)) in limits.iter_mut().zip(OPTIONS) {
            *slot = match args.get(*name) {
                Some(v) => usize::try_from(v.as_u64()?)
                    .ok()
                    .filter(|n| (min..=max).contains(&n))?,
                None => *default,
            };
        }
        let [before, after, matches, files, ranges, range_lines, bytes] = limits;
        Some(Self {
            before,
            after,
            matches,
            files,
            ranges,
            range_lines,
            bytes,
            merge: args
                .get("mergeOverlaps")
                .map_or(Some(true), Value::as_bool)?,
        })
    }
}

// Release path-name exclusions; this is not a detector for sensitive values
// embedded in an otherwise ordinary explicitly granted text file.
fn ordinary_path(path: &str) -> bool {
    if path.is_empty()
        || path.len() > MAX_PATH_BYTES
        || path.contains(['\\', ':'])
        || path.chars().any(char::is_control)
    {
        return false;
    }
    let folded = path.to_lowercase();
    let mut components = folded.rsplit('/');
    let leaf = components.next().unwrap_or_default();
    if folded.split('/').any(|part| {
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
    }) || folded.contains("gcloud/credentials")
    {
        return false;
    }
    let env_template = [
        ".env.example",
        ".env.template",
        ".env.sample",
        ".env.defaults",
    ]
    .contains(&leaf);
    if (!env_template && (leaf == ".env" || leaf.starts_with(".env.") || leaf.starts_with(".env-")))
        || [
            "id_rsa",
            "id_ed25519",
            ".npmrc",
            ".pypirc",
            ".netrc",
            "kubeconfig",
        ]
        .contains(&leaf)
        || [".pem", ".key", ".p12", ".pfx"]
            .iter()
            .any(|extension| leaf.ends_with(extension))
        || ["secret.", "secrets.", "credential.", "credentials."]
            .iter()
            .any(|prefix| leaf.starts_with(prefix))
        || (leaf.ends_with(".json")
            && (leaf.starts_with("firebase-adminsdk") || leaf.starts_with("service-account")))
    {
        return false;
    }
    true
}

fn split_lines(text: &str) -> Option<Vec<&str>> {
    if text.is_empty() {
        return Some(Vec::new());
    }
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        if matches!(bytes[i], b'\r' | b'\n') {
            if lines.len() >= MAX_LINES - 1 {
                return None;
            }
            lines.push(&text[start..i]);
            if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                i += 1;
            }
            start = i + 1;
        }
        i += 1;
    }
    lines.push(&text[start..]);
    Some(lines)
}

use crate::search_context_ranges::{fit, windows};

struct Source<'a> {
    path: &'a str,
    text: String,
}

pub(crate) fn call(
    args: &Map<String, Value>,
    workspace: &str,
    granted: &BTreeSet<String>,
    mut read_granted: impl FnMut(&str) -> Result<Vec<u8>, &'static str>,
) -> Result<Value, &'static str> {
    if args.get("workspace").and_then(Value::as_str) != Some(workspace)
        || args.keys().any(|key| {
            !matches!(
                key.as_str(),
                "workspace" | "paths" | "pattern" | "mergeOverlaps"
            ) && !OPTIONS.iter().any(|(name, ..)| key == name)
        })
    {
        return Err(REFUSED);
    }
    let lim = Limits::parse(args).ok_or(REFUSED)?;
    let pattern = args
        .get("pattern")
        .and_then(Value::as_str)
        .filter(|text| {
            text.len() <= MAX_PATTERN_BYTES
                && !text.trim().is_empty()
                && !text.chars().any(char::is_control)
        })
        .ok_or(REFUSED)?;
    let selected = args
        .get("paths")
        .and_then(Value::as_array)
        .filter(|paths| (1..=MAX_FILES).contains(&paths.len()))
        .ok_or(REFUSED)?;
    let mut seen = BTreeSet::new();
    let mut path_list = Vec::new();
    for entry in selected {
        let path = entry
            .as_str()
            .filter(|path| granted.contains(*path) && ordinary_path(path))
            .ok_or(REFUSED)?;
        if !seen.insert(path) {
            return Err(REFUSED);
        }
        path_list.push(path);
    }
    let mut read = Vec::with_capacity(path_list.len());
    let mut loaded = 0;
    for path in path_list {
        let bytes = read_granted(path).map_err(|_| REFUSED)?;
        if bytes.len() > MAX_FILE_BYTES
            || loaded + bytes.len() > MAX_INPUT_BYTES
            || bytes
                .iter()
                .any(|b| *b < 0x20 && !matches!(*b, b'\n' | b'\r' | b'\t'))
        {
            return Err(REFUSED);
        }
        loaded += bytes.len();
        read.push(Source {
            path,
            text: String::from_utf8(bytes).map_err(|_| REFUSED)?,
        });
    }
    let by_file = read
        .iter()
        .map(|f| split_lines(&f.text))
        .collect::<Option<Vec<_>>>()
        .ok_or(REFUSED)?;
    let mut hits = vec![Vec::<usize>::new(); read.len()];
    let mut match_count = 0;
    let mut hit_limit = false;
    'files: for (index, lines) in by_file.iter().enumerate() {
        for (line, text) in lines.iter().enumerate() {
            if text.contains(pattern) {
                if match_count == lim.matches {
                    hit_limit = true;
                    break 'files;
                }
                hits[index].push(line);
                match_count += 1;
            }
        }
    }
    let matched_files = hits.iter().filter(|lines| !lines.is_empty()).count();
    let mut omitted_files = matched_files.saturating_sub(lim.files);
    let mut omitted_ranges = 0;
    let mut returned_bytes = 0;
    let mut returned_ranges = 0;
    let mut context_hits = 0;
    let mut trimmed = false;
    let mut files = Vec::new();
    for (index, numbers) in hits
        .iter()
        .enumerate()
        .filter(|(_, n)| !n.is_empty())
        .take(lim.files)
    {
        if returned_bytes >= lim.bytes {
            omitted_files += 1;
            continue;
        }
        let lines = &by_file[index];
        let file = &read[index];
        let all = windows(
            numbers,
            lines.len() - 1,
            lim.before,
            lim.after,
            lim.range_lines,
            lim.merge,
        );
        let mut ranges = Vec::new();
        let mut file_hits = BTreeSet::new();
        omitted_ranges += all.len().saturating_sub(lim.ranges);
        for window in all.iter().take(lim.ranges) {
            let remaining = lim.bytes - returned_bytes;
            if remaining == 0 {
                omitted_ranges += 1;
                continue;
            }
            let (row, bytes, selected, short) = fit(lines, window, remaining);
            ranges.push(row);
            file_hits.extend(selected);
            returned_bytes += bytes;
            trimmed |= short;
        }
        if !ranges.is_empty() {
            returned_ranges += ranges.len();
            context_hits += file_hits.len();
            files.push(json!({"path":file.path,"sha256":format!("{:x}",Sha256::digest(file.text.as_bytes())),
                "bytes":file.text.len(),"lineCount":lines.len(),"matchCount":numbers.len(),
                "returnedMatchCount":file_hits.len(),"ranges":ranges}));
        }
    }
    let context_truncated = omitted_files != 0 || omitted_ranges != 0 || trimmed;
    let result = json!({
        "mode":"context","workspace":workspace,"scope":"explicitFileGrant",
        "selectedFileCount":read.len(),"atomicMultiFileSnapshot":false,"completeRepositoryEvidence":false,
        "matchCount":match_count+usize::from(hit_limit),"matchCountIsLowerBound":hit_limit,
        "truncated":hit_limit||context_truncated,
        "contextBefore":lim.before,"contextAfter":lim.after,"groupByFile":true,"mergeOverlaps":lim.merge,
        "maxFiles":lim.files,"maxRangesPerFile":lim.ranges,"maxRangeLines":lim.range_lines,"maxBytes":lim.bytes,
        "returnedFileCount":files.len(),"returnedRangeCount":returned_ranges,"contextMatchCount":context_hits,
        "returnedBytes":returned_bytes,"omittedFiles":omitted_files,"omittedRanges":omitted_ranges,
        "contextTruncated":context_truncated,"files":files
    });
    let reply = json!({"content":[{"type":"text","text":"Literal matches with bounded context in the selected granted files."}],
        "structuredContent":result,"isError":false});
    if serde_json::to_vec(&reply).map_err(|_| REFUSED)?.len() > MAX_RESPONSE_BYTES {
        return Err(REFUSED);
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn grant() -> BTreeSet<String> {
        ["a.txt", "b.txt", ".env", "outer/.aws/data"]
            .map(str::to_owned)
            .into()
    }
    #[test]
    fn validates_every_path_and_option_before_any_read() {
        for request in [
            json!({"workspace":"repo","pattern":"hit","paths":["a.txt","outside.txt"]}),
            json!({"workspace":"repo","pattern":"hit","paths":["a.txt",".env"]}),
            json!({"workspace":"repo","pattern":"hit","paths":["a.txt","outer/.aws/data"]}),
            json!({"workspace":"repo","pattern":"hit","paths":["a.txt","a.txt"]}),
            json!({"workspace":"repo","pattern":"hit","paths":["a.txt"],"maxBytes":999}),
            json!({"workspace":"repo","pattern":"hit","paths":["a.txt"],"regex":true}),
        ] {
            assert_eq!(
                call(request.as_object().unwrap(), "repo", &grant(), |_| panic!(
                    "should not read"
                )),
                Err(REFUSED)
            );
        }
    }
    #[test]
    fn selected_files_are_read_once_and_match_bound_is_explicit() {
        let args =
            json!({"workspace":"repo","pattern":"hit","paths":["b.txt","a.txt"],"maxResults":1});
        let mut read = Vec::new();
        let response = call(args.as_object().unwrap(), "repo", &grant(), |path| {
            read.push(path.to_owned());
            Ok(b"head\r\nhit\r".to_vec())
        })
        .unwrap();
        assert_eq!(read, ["b.txt", "a.txt"]);
        let result = &response["structuredContent"];
        assert_eq!(result["matchCount"], 2);
        assert_eq!(result["matchCountIsLowerBound"], true);
        assert_eq!(result["files"][0]["path"], "b.txt");
        assert_eq!(result["files"][0]["lineCount"], 3);
        assert_eq!(result["files"][0]["ranges"][0]["content"], "head\nhit\n");
    }
}
