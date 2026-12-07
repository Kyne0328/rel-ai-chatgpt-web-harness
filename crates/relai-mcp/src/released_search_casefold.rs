//! Conservative Rel.AI 1.3.0 compact, fixed ignoreCase subset. Git's C/UTF-8
//! matching and JavaScript's fallback do not agree on Unicode. Admit only
//! an ASCII needle and whole NUL-free ASCII text for every eligible grant
//! member; never report hits or a clean miss if any member cannot be admitted.
//! This module is pure except for the caller's existing stable read callback.
//! It is not registered and does not open paths, evaluate regex, or run Git.
use serde_json::{Map, Value, json};
use std::{collections::BTreeSet, io};

pub(crate) const MAX_FILE_BYTES: u64 = 96 * 1024;
const MAX_SCAN_BYTES: u64 = 512 * 1024;
const MAX_MATCH_BYTES: usize = 48 * 1024;
const MAX_PATHS: usize = 100;
const MAX_PATTERN_BYTES: usize = 1000;
const MAX_LINE_UNITS: usize = 400;
const DEFAULT_RESULTS: f64 = 200.0;
const MAX_RESULTS: f64 = 1000.0;
const BAD_ARGUMENTS: &str =
    "Case-insensitive compact search requires one fixed ASCII literal and an explicit file grant.";
const UNAVAILABLE: &str = "Case-insensitive search unavailable. Every eligible granted file must be readable in full as bounded, NUL-free ASCII text with LF or CRLF line endings.";

fn literal(value: &str, allow_tab: bool) -> bool {
    value.len() <= MAX_PATTERN_BYTES
        && value.is_ascii()
        && !value.trim().is_empty()
        && !value
            .bytes()
            .any(|c| c.is_ascii_control() && !(allow_tab && c == b'\t'))
}

fn ascii_text(bytes: &[u8]) -> Result<&str, &'static str> {
    if bytes.len() as u64 > MAX_FILE_BYTES
        || !bytes.is_ascii()
        || bytes.contains(&0)
        || bytes
            .iter()
            .enumerate()
            .any(|(offset, byte)| *byte == b'\r' && bytes.get(offset + 1) != Some(&b'\n'))
    {
        return Err(UNAVAILABLE);
    }
    std::str::from_utf8(bytes).map_err(|_| UNAVAILABLE)
}

fn stable_hits(
    text: &str,
    folded_pattern: &str,
    path: &str,
    limit: usize,
    matches: &mut Vec<Value>,
    match_bytes: &mut usize,
) -> Result<bool, &'static str> {
    // Same-length ASCII case conversion cannot move source coordinates. Scan
    // the whole line even when its expression lies past the returned prefix.
    let lowered = text.to_ascii_lowercase();
    for (index, (original, folded)) in text.lines().zip(lowered.lines()).enumerate() {
        if !folded.contains(folded_pattern) {
            continue;
        }
        if matches.len() == limit {
            return Ok(true);
        }
        let prefix = original.get(..MAX_LINE_UNITS).unwrap_or(original);
        let hit = json!({"path":path,"line":index+1,"text":prefix});
        let size = serde_json::to_vec(&hit).map_err(|_| UNAVAILABLE)?.len() + 1;
        if size > MAX_MATCH_BYTES - *match_bytes {
            return Ok(true);
        }
        *match_bytes += size;
        matches.push(hit);
    }
    Ok(false)
}

/// The existing trusted descriptor reader must charge pre-read metadata
/// length before reading and preserve the charge on error. This branch
/// makes no successful reply if any eligible requested file cannot be
/// read and admitted under the whole-file and aggregate caps.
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
        || args.get("ignoreCase") != Some(&Value::Bool(true))
        || args.get("mode").and_then(Value::as_str) != Some("compact")
        || args
            .get("action")
            .is_some_and(|action| action.as_str() != Some("text"))
        || paths.is_empty()
        || paths.len() > MAX_PATHS
    {
        return Err(BAD_ARGUMENTS);
    }
    let pattern = args
        .get("pattern")
        .and_then(Value::as_str)
        .filter(|value| literal(value, allow_tab))
        .ok_or(BAD_ARGUMENTS)?;
    let folded_pattern = pattern.to_ascii_lowercase();
    let limit = args
        .get("maxResults")
        .map(Value::as_f64)
        .unwrap_or(Some(DEFAULT_RESULTS))
        .filter(|n| (1.0..=MAX_RESULTS).contains(n))
        .ok_or(BAD_ARGUMENTS)?
        .ceil() as usize;

    let mut remaining = MAX_SCAN_BYTES;
    let mut verified_ascii_files = 0;
    let mut scanned_files = 0;
    let mut omitted_granted_paths = 0;
    let mut encountered_more = false;
    let mut match_bytes = 0;
    let mut matches = Vec::new();
    for path in paths {
        if !eligible(path) {
            omitted_granted_paths += 1;
            continue;
        }
        let before = remaining;
        let file = read(path, &mut remaining);
        let charged = before.checked_sub(remaining).ok_or(UNAVAILABLE)?;
        let bytes = file.map_err(|_| UNAVAILABLE)?;
        if charged > MAX_FILE_BYTES || bytes.len() as u64 != charged {
            return Err(UNAVAILABLE);
        }
        let text = ascii_text(&bytes)?;
        verified_ascii_files += 1;
        // Even after an extra hit proves the truncated lower bound, admit
        // every remaining eligible snapshot. Refuse rather than silently
        // hiding unsupported Unicode, content, or unreadable grant members.
        if !encountered_more {
            scanned_files += 1;
            encountered_more = stable_hits(
                text,
                &folded_pattern,
                path,
                limit,
                &mut matches,
                &mut match_bytes,
            )?;
        }
    }
    if verified_ascii_files == 0 {
        return Err(UNAVAILABLE);
    }
    let match_count = matches.len() + usize::from(encountered_more);
    let truncated = encountered_more || omitted_granted_paths != 0;
    let next = if match_count != 0 {
        "Read only the relevant ranges with relai_read { paths, startLine, endLine }."
    } else if truncated {
        "No matches in the eligible ASCII part of the grant. Some granted files were not searched."
    } else {
        "No matches in the explicit ASCII grant. Try a shorter literal pattern or relai_snapshot for granted file names."
    };
    let mut visible = format!("Rel.AI operation succeeded.\nWorkspace: {workspace}");
    for hit in matches.iter().take(5) {
        let path = hit.get("path").and_then(Value::as_str).ok_or(UNAVAILABLE)?;
        let line = hit.get("line").and_then(Value::as_u64).ok_or(UNAVAILABLE)?;
        let text = hit.get("text").and_then(Value::as_str).ok_or(UNAVAILABLE)?;
        visible.push_str(&format!("\nMatch {path}:{line}: {text}"));
    }
    Ok(json!({
        "content":[{"type":"text","text":visible}],
        "structuredContent":{
            "ok":true,"workspace":workspace,"pattern":pattern,"matches":matches,
            "matchCount":match_count,"truncated":truncated,"next":next,
            "coverage":"explicitFileGrant","caseMatching":"asciiOnly",
            "scannedFiles":scanned_files,"unavailableFiles":0,
            "verifiedAsciiFiles":verified_ascii_files,"omittedGrantedPaths":omitted_granted_paths,
            "unsearchedGrantedFiles":verified_ascii_files-scanned_files
        },
        "isError":false
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    // Match the exact ASCII fixture and released fields in
    // replay-released-search-ignore-case.mjs, independent of native runtime.
    fn fixture() -> String {
        [
            "LIT[*] original case",
            "lower lit[*] lit[*]",
            "LiT[*]",
            "literal [*]",
            "I",
            "i",
            "K",
            "k",
            "S",
            "s",
            "SS",
            &format!("{} nEEdle not inside the returned prefix", "a".repeat(400)),
            "",
        ]
        .join("\r\n")
    }

    fn paths(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|path| (*path).to_owned()).collect()
    }

    fn request(pattern: &str, cap: Option<Value>) -> Map<String, Value> {
        let mut request = json!({
            "workspace":"here","fixed":true,"ignoreCase":true,"mode":"compact","pattern":pattern
        })
        .as_object()
        .unwrap()
        .clone();
        if let Some(cap) = cap {
            request.insert("maxResults".to_owned(), cap);
        }
        request
    }

    fn charge(body: &[u8], budget: &mut u64) -> io::Result<Vec<u8>> {
        let len = body.len() as u64;
        if len > MAX_FILE_BYTES || len > *budget {
            return Err(io::Error::other("private fixture read limit"));
        }
        *budget -= len;
        Ok(body.to_vec())
    }

    #[test]
    fn exact_pinned_positions_original_case_fractional_limit_and_clipping() {
        let original = fixture();
        for (pattern, cap, lines, count, truncated) in [
            ("lit[*]", None, &[1, 2, 3][..], 3, false),
            ("lit[*]", Some(json!(1.5)), &[1, 2][..], 3, true),
            ("i", None, &[1, 2, 3, 4, 5, 6, 12][..], 7, false),
            ("k", None, &[7, 8][..], 2, false),
            ("s", None, &[1, 9, 10, 11, 12][..], 5, false),
            ("ss", None, &[11][..], 1, false),
            ("needle", None, &[12][..], 1, false),
            ("absent", None, &[][..], 0, false),
        ] {
            let call_count = Cell::new(0);
            let value = call(
                &request(pattern, cap),
                "here",
                &paths(&["owned.txt"]),
                |member| member == "owned.txt",
                |member, remaining| {
                    assert_eq!(member, "owned.txt");
                    call_count.set(call_count.get() + 1);
                    charge(original.as_bytes(), remaining)
                },
            )
            .unwrap();
            let facts = &value["structuredContent"];
            let compare = lines
                .iter()
                .map(|line| {
                    let text = original.lines().nth(line - 1).unwrap();
                    json!({"path":"owned.txt","line":line,"text":text.get(..400).unwrap_or(text)})
                })
                .collect::<Vec<_>>();
            assert_eq!(facts["matches"], json!(compare), "{pattern}");
            assert_eq!(facts["matchCount"], count);
            assert_eq!(facts["pattern"], pattern);
            assert_eq!(facts["truncated"], truncated);
            assert_eq!(facts["caseMatching"], "asciiOnly");
            assert_eq!(facts["verifiedAsciiFiles"], 1);
            assert_eq!(call_count.get(), 1);
        }
    }

    #[test]
    fn a_later_unsupported_or_unreadable_file_discards_even_truncated_hits() {
        let pair = paths(&["a.txt", "b.txt"]);
        for unsupported in [
            "K".as_bytes(),
            "ſ".as_bytes(),
            "İ".as_bytes(),
            "🦀".as_bytes(),
            b"lit[*]\r",
            b"one\rinside",
            b"abc\0",
            &[0xff],
        ] {
            let mut seen = Vec::new();
            let result = call(
                &request("lit[*]", Some(json!(1))),
                "here",
                &pair,
                |_| true,
                |member, remaining| {
                    seen.push(member.to_owned());
                    charge(
                        if member == "a.txt" {
                            b"lit[*]\nLIT[*]\n"
                        } else {
                            unsupported
                        },
                        remaining,
                    )
                },
            );
            assert_eq!(result, Err(UNAVAILABLE));
            assert_eq!(seen, ["a.txt", "b.txt"]);
        }
        let unreadable = call(
            &request("lit[*]", None),
            "here",
            &pair,
            |_| true,
            |member, remaining| {
                if member == "a.txt" {
                    charge(b"LIT[*]", remaining)
                } else {
                    *remaining -= 1;
                    Err(io::Error::other("sensitive internal path and details"))
                }
            },
        );
        assert_eq!(unreadable, Err(UNAVAILABLE));
    }

    #[test]
    fn matching_controls_reject_before_eligible_selection_or_any_open() {
        let selection = paths(&["a.txt"]);
        let base = request("lit[*]", None);
        let refuses = |args| {
            assert_eq!(
                call(
                    &args,
                    "here",
                    &selection,
                    |_| unreachable!(),
                    |_, _| { unreachable!() }
                ),
                Err(BAD_ARGUMENTS)
            );
        };
        for (key, value) in [
            ("workspace", json!("outside")),
            ("ignoreCase", json!(false)),
            ("ignoreCase", Value::Null),
            ("fixed", json!(false)),
            ("mode", json!("context")),
            ("action", json!("semantic")),
            ("pattern", json!("i\u{307}")),
            ("pattern", json!("lit\n[*]")),
            ("pattern", json!("\0")),
            ("pattern", json!("   ")),
            ("pattern", json!("x".repeat(1001))),
            ("maxResults", json!(0)),
            ("maxResults", json!(1001)),
            ("maxResults", json!("2")),
            ("root", json!("/tmp")),
            ("path", json!("a.txt")),
            ("paths", json!(["a.txt"])),
            ("glob", json!("*.txt")),
            ("queries", json!(["lit[*]"])),
            ("work_id", json!("inert-task")),
        ] {
            let mut bad = base.clone();
            bad.insert(key.to_owned(), value);
            refuses(bad);
        }
        let mut absent = base;
        absent.remove("ignoreCase");
        refuses(absent);
    }

    #[test]
    fn omitted_paths_never_open_and_explicitly_mark_incomplete() {
        let pair = paths(&["a.txt", "protected-do-not-name.txt"]);
        let reply = call(
            &request("missing", None),
            "here",
            &pair,
            |path| path == "a.txt",
            |path, budget| {
                assert_eq!(path, "a.txt");
                charge(b"allowed", budget)
            },
        )
        .unwrap();
        let facts = &reply["structuredContent"];
        assert_eq!(facts["matchCount"], 0);
        assert_eq!(facts["verifiedAsciiFiles"], 1);
        assert_eq!(facts["omittedGrantedPaths"], 1);
        assert_eq!(facts["truncated"], true);
        assert!(!reply.to_string().contains("protected-do-not-name"));
        assert_eq!(
            call(
                &request("missing", None),
                "here",
                &pair,
                |_| false,
                |_, _| unreachable!()
            ),
            Err(UNAVAILABLE)
        );
    }

    #[test]
    fn read_budget_stays_hard_and_a_zero_byte_member_is_still_admitted() {
        let members = paths(&["a", "b", "c", "d", "e", "f", "g"]);
        let body = vec![b'x'; MAX_FILE_BYTES as usize];
        let calls = Cell::new(0);
        let arguments = request("absent", None);
        let result = call(
            &arguments,
            "here",
            &members,
            |_| true,
            |member, budget| {
                calls.set(calls.get() + 1);
                assert_eq!(*budget, MAX_SCAN_BYTES - MAX_FILE_BYTES * (calls.get() - 1));
                assert_ne!(member, "g");
                charge(&body, budget)
            },
        );
        assert_eq!(result, Err(UNAVAILABLE));
        assert_eq!(calls.get(), 6);
        let remaining = (MAX_SCAN_BYTES - 5 * MAX_FILE_BYTES) as usize;
        let result = call(
            &arguments,
            "here",
            &members,
            |_| true,
            |member, budget| {
                let chunk = match member {
                    "f" => &body[..remaining],
                    "g" => &[],
                    _ => &body,
                };
                charge(chunk, budget)
            },
        )
        .unwrap();
        assert_eq!(result["structuredContent"]["verifiedAsciiFiles"], 7);
        assert_eq!(result["structuredContent"]["truncated"], false);
        for change in [-1_i64, 0, 2, MAX_FILE_BYTES as i64 + 1] {
            let result = call(
                &arguments,
                "here",
                &paths(&["a"]),
                |_| true,
                |_, budget| {
                    *budget = budget.checked_add_signed(-change).unwrap();
                    Ok(vec![b'x'])
                },
            );
            assert_eq!(result, Err(UNAVAILABLE));
        }
    }
}
