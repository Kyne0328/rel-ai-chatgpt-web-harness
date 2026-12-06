//! Rel.AI 1.3.0 compact fixed-text search, restricted to the existing grant.
//! No regex, Git, process, project discovery, index, or workflow authorization.
use serde_json::{Map, Value, json};
use std::{collections::BTreeSet, io};

pub(crate) const NAME: &str = "relai_search";
pub(crate) const MAX_FILE_BYTES: u64 = 96 * 1024;
const MAX_SCAN_BYTES: u64 = 512 * 1024;
const MAX_MATCH_BYTES: usize = 48 * 1024;
const MAX_PATHS: usize = 100;
const MAX_PATTERN_UTF16_UNITS: usize = 1000;
const MAX_LINE_UNITS: usize = 400;
const DEFAULT_RESULTS: f64 = 200.0;
const MAX_RESULTS: f64 = 1000.0;
pub(crate) const REFUSED: &str = "Search denied or fixed compact search arguments are invalid.";

pub(crate) fn tool() -> Value {
    json!({
        "name":NAME,"title":"Search Repository",
        "description":"Literal search of explicitly granted text files only. Require fixed:true and mode:'compact'. An optional glob narrows the search to one exact, explicitly granted ordinary file path; wildcard patterns are not supported. Matching is case-sensitive by default. With ignoreCase:true the pattern must be ASCII and every eligible granted file must be readable in full as bounded, NUL-free ASCII with LF or CRLF line endings. If any eligible file is unavailable or unsupported, the entire case-insensitive call is unavailable and returns no partial hits. No workspace scan, regular expression, semantic search, command or external root.",
        "inputSchema":{"type":"object","additionalProperties":false,
            "required":["workspace","pattern","fixed","mode"],
            "properties":{
                "workspace":{"type":"string"},
                "action":{"type":"string","enum":["text"]},
                "mode":{"type":"string","enum":["compact"]},
                "fixed":{"type":"boolean","const":true},
                "ignoreCase":{"type":"boolean","default":false,"description":"When true, compare ASCII case only. This requires the entire eligible file grant to meet the ASCII and line-ending limits; it is not Unicode case folding."},
                "pattern":{"type":"string","minLength":1,"maxLength":MAX_PATTERN_UTF16_UNITS},
                "glob":{"type":"string","minLength":1,"maxLength":4096,"description":"One exact granted project-relative ordinary file path. No wildcards or pathspec syntax."},
                "maxResults":{"type":"number","minimum":1,"maximum":MAX_RESULTS}
            }},
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
    })
}

/// Recognize only the literal subset shared by released Git and filesystem search.
/// This does not check authority or existence; the pinned grant does both.
pub(crate) fn literal_file_selector(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 4096
        && path == path.trim()
        && path.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._- ".contains(&b))
        })
}

fn clipped_line(line: &str) -> &str {
    let mut units = 0;
    for (byte, c) in line.char_indices() {
        units += c.len_utf16();
        if units > MAX_LINE_UNITS {
            return &line[..byte];
        }
    }
    line
}

/// The trusted callback must charge the actual pre-read length before reading
/// any bytes, including when a later descriptor stability check fails. A failed
/// read must not increase the budget or return any unverified source bytes.
pub(crate) fn call(
    args: &Map<String, Value>,
    workspace: &str,
    paths: &BTreeSet<String>,
    eligible: impl Fn(&str) -> bool,
    read: impl FnMut(&str, &mut u64) -> io::Result<Vec<u8>>,
) -> Result<Value, &'static str> {
    call_literal(args, workspace, paths, eligible, false, read)
}

pub(crate) fn call_with_tabs(
    args: &Map<String, Value>,
    workspace: &str,
    paths: &BTreeSet<String>,
    eligible: impl Fn(&str) -> bool,
    read: impl FnMut(&str, &mut u64) -> io::Result<Vec<u8>>,
) -> Result<Value, &'static str> {
    call_literal(args, workspace, paths, eligible, true, read)
}

fn call_literal(
    args: &Map<String, Value>,
    workspace: &str,
    paths: &BTreeSet<String>,
    eligible: impl Fn(&str) -> bool,
    allow_tab: bool,
    mut read: impl FnMut(&str, &mut u64) -> io::Result<Vec<u8>>,
) -> Result<Value, &'static str> {
    if args.keys().any(|field| {
        !matches!(
            field.as_str(),
            "workspace" | "action" | "pattern" | "fixed" | "mode" | "ignoreCase" | "maxResults"
        )
    }) || args.get("workspace").and_then(Value::as_str) != Some(workspace)
        || args.get("fixed") != Some(&Value::Bool(true))
        || args.get("mode").and_then(Value::as_str) != Some("compact")
        || args
            .get("action")
            .is_some_and(|x| x.as_str() != Some("text"))
        || args
            .get("ignoreCase")
            .is_some_and(|x| x != &Value::Bool(false))
        || paths.is_empty()
        || paths.len() > MAX_PATHS
    {
        return Err(REFUSED);
    }
    let pattern = args
        .get("pattern")
        .and_then(Value::as_str)
        .filter(|p| {
            // The 1.3.0 guard uses JavaScript String.length. Match its
            // UTF-16 unit limit without changing file or response byte bounds.
            p.encode_utf16().take(MAX_PATTERN_UTF16_UNITS + 1).count() <= MAX_PATTERN_UTF16_UNITS
                && !p.trim().is_empty()
                && (!allow_tab
                    || !p
                        .trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
                        .is_empty())
                && !p
                    .chars()
                    .any(|c| c.is_control() && !(allow_tab && c == '\t'))
        })
        .ok_or(REFUSED)?;
    let limit = args
        .get("maxResults")
        .map(Value::as_f64)
        .unwrap_or(Some(DEFAULT_RESULTS))
        .filter(|v| (1.0..=MAX_RESULTS).contains(v))
        .ok_or(REFUSED)?
        .ceil() as usize;

    let selected: Vec<_> = paths.iter().filter(|p| eligible(p)).collect();
    let mut scanned = 0;
    let mut unavailable = 0;
    let mut remaining = MAX_SCAN_BYTES;
    let mut encountered_more = false;
    let mut match_bytes = 0;
    let mut matches = Vec::new();
    'files: for path in &selected {
        if remaining == 0 {
            break;
        }
        let before = remaining;
        let file = read(path, &mut remaining);
        // A malformed transport implementation must fail closed; a data-layer
        // failure may consume but cannot refund any part of this request budget.
        let consumed = before.checked_sub(remaining).ok_or(REFUSED)?;
        if consumed > MAX_FILE_BYTES {
            return Err(REFUSED);
        }
        let body = match file {
            Ok(body) if body.len() as u64 == consumed => body,
            Ok(_) => return Err(REFUSED),
            Err(_) => {
                unavailable += 1;
                continue;
            }
        };
        let Ok(text) = std::str::from_utf8(&body) else {
            unavailable += 1;
            continue;
        };
        if body.contains(&0) {
            unavailable += 1;
            continue;
        }
        scanned += 1;
        for (i, line) in text.lines().enumerate() {
            if !line.contains(pattern) {
                continue;
            }
            let hit = json!({"path":path,"line":i+1,"text":clipped_line(line)});
            // An observed extra match proves lower-bound truncation without
            // scanning unrelated or unavailable files for a claimed total.
            let size = serde_json::to_vec(&hit).map_err(|_| REFUSED)?.len() + 1;
            if matches.len() == limit || size > MAX_MATCH_BYTES - match_bytes {
                encountered_more = true;
                break 'files;
            }
            match_bytes += size;
            matches.push(hit);
        }
    }
    let omitted_paths = paths.len() - selected.len();
    let remaining_paths = selected.len() - (scanned + unavailable);
    let partial =
        encountered_more || unavailable != 0 || remaining_paths != 0 || omitted_paths != 0;
    let match_count = matches.len() + usize::from(encountered_more);
    let ok = scanned != 0;
    let next = if match_count > 0 {
        "Read only the relevant ranges with relai_read { paths, startLine, endLine }."
    } else if partial {
        "No matches in the available part of the grant. Some granted files could not be searched."
    } else {
        "No matches in the explicit grant. Try a shorter literal pattern or relai_snapshot for granted file names."
    };
    let mut visible = if ok {
        format!("Rel.AI operation succeeded.\nWorkspace: {workspace}")
    } else {
        format!(
            "Rel.AI operation failed.\nWorkspace: {workspace}\nError: None of the granted files could be searched."
        )
    };
    for hit in matches.iter().take(5) {
        let path = hit["path"].as_str().expect("typed path");
        let line = hit["line"].as_u64().expect("typed line");
        let text = hit["text"].as_str().expect("typed line text");
        visible.push_str(&format!("\nMatch {path}:{line}: {text}"));
    }
    let mut out = json!({
        "ok":ok,"workspace":workspace,"pattern":pattern,"matches":matches,
        "matchCount":match_count,"truncated":partial,"next":next,
        "coverage":"explicitFileGrant","scannedFiles":scanned,"unavailableFiles":unavailable,
        "omittedGrantedPaths":omitted_paths,"unsearchedGrantedFiles":remaining_paths
    });
    if !ok {
        out["error"] = json!("None of the granted files could be searched.");
    }
    Ok(json!({"content":[{"type":"text","text":visible}],"structuredContent":out,"isError":!ok}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn grants(paths: &[&str]) -> BTreeSet<String> {
        paths.iter().map(|p| p.to_string()).collect()
    }
    fn args(lim: f64) -> Value {
        json!({"workspace":"w","fixed":true,"mode":"compact","pattern":"lit[*]","maxResults":lim})
    }
    fn exact_reader(text: &str, remaining: &mut u64) -> io::Result<Vec<u8>> {
        *remaining -= text.len() as u64;
        Ok(text.as_bytes().to_vec())
    }
    #[test]
    fn exact_selector_rejects_pathspec_and_noncanonical_paths() {
        for path in [
            "a.txt",
            "docs/v1/a b.txt",
            "docs/.ordinary.txt",
            "a".repeat(4096).as_str(),
        ] {
            assert!(literal_file_selector(path), "{path}");
        }
        for path in [
            "",
            "/a",
            "a/",
            "a//b",
            ".",
            "..",
            "a/../b",
            "a/./b",
            "a\\b",
            "C:/a",
            "a:*",
            "a[2]",
            "a?",
            "a{b}",
            " a",
            "a ",
            "a ",
            "a\t",
            "a\n",
            "a".repeat(4097).as_str(),
        ] {
            assert!(!literal_file_selector(path), "{path}");
        }
    }

    #[test]
    fn exact_literal_flattens_crlf_and_reports_only_lower_bound() {
        let out = call(
            args(1.5).as_object().unwrap(),
            "w",
            &grants(&["z.txt", "a.txt", "secret.txt"]),
            |p| p != "secret.txt",
            |_, left| exact_reader("LIT[*]\r\nlit[*]\r\nlit[*]\r\nlit[*]", left),
        )
        .unwrap();
        let out = &out["structuredContent"];
        assert_eq!(out["matchCount"], 3);
        assert_eq!(out["matches"].as_array().unwrap().len(), 2);
        assert_eq!(
            out["matches"][0],
            json!({"line":2,"path":"a.txt","text":"lit[*]"})
        );
        assert_eq!(out["unsearchedGrantedFiles"], 1);
        assert_eq!(out["omittedGrantedPaths"], 1);
        assert_eq!(out["truncated"], true);
        assert!(!out.to_string().contains("secret.txt"));
    }
    #[test]
    fn invalid_modes_and_unknown_roots_do_not_open_any_file() {
        for (name, bad) in [
            ("mode", json!("auto")),
            ("fixed", json!(false)),
            ("regex", json!(".")),
            ("root", json!("/tmp")),
            ("ignoreCase", json!(true)),
            ("pattern", json!("a\nb")),
        ] {
            let mut bad_request = args(2.0);
            bad_request[name] = bad;
            let result = call(
                bad_request.as_object().unwrap(),
                "w",
                &grants(&["a.txt"]),
                |_| unreachable!(),
                |_, _| unreachable!(),
            );
            assert!(result.is_err());
        }
    }
    #[test]
    fn pattern_maximum_counts_utf16_units_not_utf8_bytes_or_unicode_scalars() {
        for (pattern, admitted) in [
            ("界".repeat(334), true),
            ("界".repeat(1000), true),
            ("😀".repeat(500), true),
            (format!("{}x", "😀".repeat(500)), false),
            ("界".repeat(1001), false),
            ("x".repeat(1001), false),
        ] {
            let mut request = args(1.0);
            request["pattern"] = json!(pattern);
            let mut reads = 0;
            let result = call(
                request.as_object().unwrap(),
                "w",
                &grants(&["one.txt"]),
                |_| true,
                |_, remaining| {
                    reads += 1;
                    exact_reader(&pattern, remaining)
                },
            );
            assert_eq!(reads, usize::from(admitted));
            if admitted {
                let output = result.unwrap();
                assert_eq!(output["structuredContent"]["matchCount"], 1);
                assert_eq!(
                    output["structuredContent"]["matches"][0]["text"],
                    clipped_line(&pattern)
                );
            } else {
                assert_eq!(result.unwrap_err(), REFUSED);
            }
        }
    }
    #[test]
    fn utf16_clip_and_failed_read_budget_are_conservative() {
        assert_eq!(clipped_line(&format!("{}🦀z", "a".repeat(399))).len(), 399);
        let all: BTreeSet<_> = (0..20).map(|n| format!("r{n:02}.txt")).collect();
        let mut calls = 0;
        let out = call(
            args(10.0).as_object().unwrap(),
            "w",
            &all,
            |_| true,
            |_, left| {
                calls += 1;
                *left -= MAX_FILE_BYTES.min(*left);
                Err(io::Error::other("a private read error"))
            },
        )
        .unwrap();
        assert_eq!(calls, 6);
        assert_eq!(out["structuredContent"]["unsearchedGrantedFiles"], 14);
        assert_eq!(out["isError"], true);
        assert!(!out.to_string().contains("private read error"));
    }
}
