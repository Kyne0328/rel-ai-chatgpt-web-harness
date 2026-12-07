//! Fixed compact literal batch projection over explicit local stdio grants.
//! Successful results use one stable read of each selected file; no query opens a file again.
use crate::released_search::REFUSED;
use serde_json::{Map, Value, json};
use std::{borrow::Cow, collections::BTreeSet, io};

pub(crate) const MAX_FILE_BYTES: u64 = 16 * 1024;
pub(crate) const MAX_SCOPE_BYTES: u64 = 8 * MAX_FILE_BYTES;
const MAX_LINES: usize = 2048;
const MAX_REPLY_BYTES: usize = 224 * 1024;
// Leaves room for the MCP envelope, eight duplicated query strings, five
// preview rows, and per-query metadata in the overall wire limit.
const MAX_MATCH_PAYLOAD_BYTES: usize = 112 * 1024;
const MAX_PATHS: usize = (MAX_SCOPE_BYTES / MAX_FILE_BYTES) as usize;
const MAX_PATH_BYTES: usize = 256;
const MAX_TERMS: usize = 8;
const TAGGED_NEXT: &str = "Batched search completed in one call. Read only the most relevant returned ranges or refine the smallest query that still needs more evidence.";
const ENCODED_LIMIT_NEXT: &str = "Read only the most relevant matches with relai_read ranges, using each exact path and its own startLine/endLine in the order you want to read. Refine the narrowest query if you need more evidence.";
const MAX_PATTERN: usize = 1000;
const MAX_BYTES: usize = 393_216;

fn eligible(path: &str) -> bool {
    path.len() <= MAX_PATH_BYTES
        && crate::released_search::literal_file_selector(path)
        && crate::released_read::ordinary(path)
}

pub(crate) fn multi_available(granted: &BTreeSet<String>) -> bool {
    (2..=MAX_PATHS).contains(&granted.len()) && granted.iter().all(|p| eligible(p))
}

// This route narrows an already eligible grant, never constructs a path from
// a selector. Refuse cross-platform aliases rather than guessing a target.
pub(crate) fn portable(path: &str) -> bool {
    crate::released_read::ordinary_navigation_label(path)
        && path.split('/').all(|part| {
            let stem = part
                .split('.')
                .next()
                .unwrap_or_default()
                .trim_end()
                .to_ascii_uppercase();
            !(part.starts_with('.')
                || part.ends_with('.')
                || part.len() > 255
                || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                || (stem.len() == 4
                    && (stem.starts_with("LPT") || stem.starts_with("COM"))
                    && stem.as_bytes()[3].is_ascii_digit()))
        })
}

fn eligible_exact_member(granted: &BTreeSet<String>, selected: &str) -> bool {
    multi_available(granted)
        && granted.iter().all(|path| portable(path))
        && granted
            .iter()
            .filter(|path| path.eq_ignore_ascii_case(selected))
            .count()
            == 1
}

pub(crate) fn tool(mut base: Value, multiple: bool) -> Value {
    if let Some(d) = base["description"].as_str() {
        let scope = if multiple {
            "Omit glob to search the whole active grant of two to eight exact ordinary UTF-8 files, never the whole workspace. Or select one existing member using its exact portable label (ordinary non-hidden ASCII names without device names or case aliases). No wildcard or directory selector. Each selected file is read once (16 KiB/2048 lines per file, 128 KiB total); if any selected file is unavailable no hits are returned. Hits follow query order, then path order, then line order. The local encoded match-row budget is maxBytes or 112 KiB, whichever is lower. Compact returnedBytes still counts context bytes (zero). Use the returned path and line to request ordered relai_read ranges."
        } else {
            "Use the exact sole granted file as glob, or omit glob when the sole grant label is ordinary and portable. Reads one snapshot of only that file. Compact returnedBytes stays zero as in 1.3.0; the encoded response has a separate 224 KiB cap."
        };
        base["description"] = json!(format!(
            "{d} Compact stdio batches use action:text and up to eight fixed literal queries. {scope} ignoreCase is ASCII-only."
        ));
    }
    let schema = &mut base["inputSchema"];
    schema["required"] = json!(["workspace", "fixed", "mode"]);
    schema["properties"]["queries"] = json!({"type":"array","minItems":1,"maxItems":MAX_TERMS,"items":{"type":"string","minLength":1,"maxLength":MAX_PATTERN}});
    if multiple {
        schema["properties"]["maxBytes"] =
            json!({"type":"number","minimum":1000,"maximum":MAX_BYTES});
        schema["allOf"] = json!([{
            "if":{"required":["queries"]},
            "then":{"required":["action"],"properties":{"mode":{"const":"compact"},
                    "glob":{"maxLength":MAX_PATH_BYTES,"pattern":"^[A-Za-z0-9_. -]+(/[A-Za-z0-9_. -]+)*$"}},
                "not":{"required":["pattern"]}},
            "else":{"required":["pattern"],"not":{"required":["maxBytes"]}}
        }]);
    } else {
        schema["allOf"] = json!([{
            "if":{"required":["queries"]},
            "then":{"required":["action"],"properties":{"mode":{"const":"compact"},"glob":{"maxLength":MAX_PATH_BYTES}},"not":{"required":["pattern"]}},
            "else":{"required":["pattern"]}
        }]);
        let legacy_else = schema["else"].take();
        let excluded = [
            "contextBefore",
            "contextAfter",
            "maxFiles",
            "maxRangesPerFile",
            "maxRangeLines",
            "groupByFile",
            "mergeOverlaps",
        ];
        schema["else"] = json!({"if":{"required":["queries"]},"then":{"not":{"anyOf":(excluded.iter().map(|k|json!({"required":[k]})).collect::<Vec<_>>())}},"else":legacy_else});
    }
    base
}

pub(crate) fn exact_pair_tool(mut base: Value) -> Value {
    if let Some(description) = base["description"].as_str() {
        base["description"] = json!(description.replace("No wildcard or directory selector.", "With exactly two portable grants, a literal directory prefix ending in /** may select exactly one of those stored labels. Other glob grammars are unsupported. This exact-pair filter also applies to a single fixed compact pattern. A horizontal tab is literal in a nonblank single compact pattern within this exact pair. With ignoreCase:true, the pattern and every selected file must be ASCII; returned lines keep their original case.").replace("wildcard patterns are not supported.", "other wildcard patterns are not supported."));
    }
    base["inputSchema"]["allOf"][0]["then"]["properties"]["glob"]["pattern"] =
        json!(r"^[A-Za-z0-9_. -]+(/[A-Za-z0-9_. -]+)*(/\*\*)?$");
    base
}

pub(crate) fn select_folder<'a>(
    granted: &'a BTreeSet<String>,
    selector: &str,
) -> Option<&'a String> {
    let prefix = selector.strip_suffix("/**")?;
    if granted.len() != 2
        || selector.len() > MAX_PATH_BYTES
        || !crate::released_search::literal_file_selector(prefix)
        || !portable(prefix)
    {
        return None;
    }
    let mut matching = granted.iter().filter(|label| {
        label
            .strip_prefix(prefix)
            .is_some_and(|suffix| suffix.starts_with('/'))
    });
    let one = matching.next()?;
    (matching.next().is_none() && eligible_exact_member(granted, one)).then_some(one)
}

fn checked_pattern(v: &Value, fold: bool) -> Option<&str> {
    let s = v.as_str()?;
    (!s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
        .is_empty()
        && s.encode_utf16().take(MAX_PATTERN + 1).count() <= MAX_PATTERN
        && !s.chars().any(|c| c.is_control() && c != '\t')
        && (!fold || s.is_ascii()))
    .then_some(s)
}

fn clip(line: &str) -> Option<&str> {
    let mut units = 0;
    for (offset, ch) in line.char_indices() {
        if units == 400 {
            return Some(&line[..offset]);
        }
        units += ch.len_utf16();
        if units > 400 {
            return None;
        }
    }
    Some(line)
}

pub(crate) fn call(
    args: &Map<String, Value>,
    alias: &str,
    granted: &BTreeSet<String>,
    mut read: impl FnMut(&str, &mut u64) -> io::Result<Vec<u8>>,
) -> Result<Value, &'static str> {
    if args.keys().any(|k| {
        !matches!(
            k.as_str(),
            "workspace"
                | "action"
                | "mode"
                | "fixed"
                | "glob"
                | "queries"
                | "ignoreCase"
                | "maxResults"
                | "maxBytes"
        )
    }) || args.get("workspace").and_then(Value::as_str) != Some(alias)
        || args.get("action").and_then(Value::as_str) != Some("text")
        || args.get("mode").and_then(Value::as_str) != Some("compact")
        || args.get("fixed") != Some(&Value::Bool(true))
    {
        return Err(REFUSED);
    }
    let paths = match args.get("glob") {
        Some(glob) => {
            let selector = glob.as_str().ok_or(REFUSED)?;
            // Selection only inspects already-held labels; the existing
            // eligible member and stable-file checks still apply.
            let path = granted
                .get(selector)
                .or_else(|| select_folder(granted, selector))
                .ok_or(REFUSED)?;
            if !eligible(path) || (granted.len() != 1 && !eligible_exact_member(granted, path)) {
                return Err(REFUSED);
            }
            vec![path.as_str()]
        }
        None if multi_available(granted) => granted.iter().map(String::as_str).collect(),
        // Read the one stored label, never the project root or an inferred path.
        None if granted.len() == 1 => vec![
            granted
                .first()
                .filter(|path| eligible(path) && portable(path))
                .map(String::as_str)
                .ok_or(REFUSED)?,
        ],
        _ => return Err(REFUSED),
    };
    let fold = args
        .get("ignoreCase")
        .map_or(Some(false), Value::as_bool)
        .ok_or(REFUSED)?;
    let limit = |field: &str, min: usize, max: usize, fallback: usize| {
        args.get(field)
            .map_or(Some(fallback), |v| {
                v.as_f64()
                    .filter(|n| (min as f64..=max as f64).contains(n))
                    .map(|n| n.floor() as usize)
            })
            .ok_or(REFUSED)
    };
    let total = limit("maxResults", 1, 1000, 200)?;
    let max_bytes = limit("maxBytes", 1000, MAX_BYTES, MAX_BYTES)?;
    let terms = args
        .get("queries")
        .and_then(Value::as_array)
        .filter(|v| (1..=MAX_TERMS).contains(&v.len()))
        .ok_or(REFUSED)?;
    let mut seen = BTreeSet::new();
    let mut unique = Vec::new();
    for v in terms {
        let term = checked_pattern(v, fold).ok_or(REFUSED)?;
        if seen.insert(term) {
            unique.push(term);
        }
    }
    let mut scan_bytes = MAX_SCOPE_BYTES;
    let snapshots = paths
        .iter()
        .map(|p| {
            let data = read(p, &mut scan_bytes).map_err(|_| REFUSED)?;
            if data.len() as u64 > MAX_FILE_BYTES
                || (fold && !data.is_ascii())
                || data.iter().enumerate().any(|(i, &b)| {
                    b < 32
                        && !matches!(b, b'\t' | b'\n')
                        && !(b == b'\r' && data.get(i + 1) == Some(&b'\n'))
                })
            {
                return Err(REFUSED);
            }
            let source = String::from_utf8(data).map_err(|_| REFUSED)?;
            if source.lines().take(MAX_LINES + 1).count() > MAX_LINES {
                return Err(REFUSED);
            }
            let comparison = fold.then(|| source.to_ascii_lowercase());
            Ok((*p, source, comparison))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let per_query = total.div_ceil(unique.len());
    let mut remaining = total;
    let mut counts = 0;
    let mut visible_count = 0;
    let mut visible = format!("Rel.AI operation succeeded.\nWorkspace: {alias}");
    let mut rows = Vec::with_capacity(unique.len());
    let mut truncated = false;
    let mut files_with_hits = BTreeSet::new();
    let mut match_bytes = 0;
    let hard_match_bytes = max_bytes.min(MAX_MATCH_PAYLOAD_BYTES);
    let mut byte_limit_hit = false;
    for &pattern in &unique {
        let term = if fold {
            Cow::Owned(pattern.to_ascii_lowercase())
        } else {
            Cow::Borrowed(pattern)
        };
        let mut matches = Vec::new();
        let mut observed = 0;
        let available = remaining.min(per_query);
        let mut child_byte_trimmed = false;
        'file: for (path, source, comparison) in &snapshots {
            for (index, (line, measured)) in source
                .lines()
                .zip(comparison.as_deref().unwrap_or(source).lines())
                .enumerate()
            {
                if !measured.contains(term.as_ref()) {
                    continue;
                }
                observed += 1;
                if observed > per_query {
                    break 'file;
                }
                if observed > available {
                    continue;
                }
                if byte_limit_hit {
                    child_byte_trimmed = true;
                    continue;
                }
                let text = clip(line).ok_or(REFUSED)?;
                let hit = json!({"path":path,"line":index+1,"text":text});
                if granted.len() > 1 {
                    let bytes = serde_json::to_vec(&hit).map_err(|_| REFUSED)?.len();
                    if bytes > hard_match_bytes - match_bytes {
                        byte_limit_hit = true;
                        child_byte_trimmed = true;
                        continue;
                    }
                    match_bytes += bytes;
                }
                matches.push(hit);
                files_with_hits.insert(*path);
                if visible_count < 5 {
                    visible.push_str(&format!("\nMatch {path}:{}: {text}", index + 1));
                    visible_count += 1;
                }
            }
        }
        counts += observed;
        remaining -= matches.len();
        let trimmed_by_batch = observed.min(per_query) > available;
        let child_truncated = observed > per_query || trimmed_by_batch || child_byte_trimmed;
        truncated |= child_truncated;
        let mut child = json!({"pattern":pattern,"matches":matches,"matchCount":observed,"truncated":child_truncated});
        if let Some(glob) = args.get("glob") {
            child["glob"] = glob.clone();
        }
        if trimmed_by_batch {
            // Tagged compact batches retain these zero context counters when
            // enforcing the shared result limit, even though no context ran.
            for key in [
                "returnedBytes",
                "returnedFileCount",
                "returnedRangeCount",
                "contextMatchCount",
            ] {
                child[key] = json!(0);
            }
            child["contextTruncated"] = json!(true);
        }
        rows.push(child);
    }
    let result_count = total - remaining;
    // The tagged result-limit behavior is already represented by the per-query
    // and top-level counters. Change guidance only when the stricter local
    // encoded-hit budget actually withholds a row from a whole-grant batch.
    // The exact-member path keeps its previous response.
    let next = if byte_limit_hit && paths.len() > 1 {
        ENCODED_LIMIT_NEXT
    } else {
        TAGGED_NEXT
    };
    let result = json!({"isError":false,"content":[{"type":"text","text":visible}],"structuredContent":{
        "ok":true,"workspace":alias,"queries":unique,"queryCount":unique.len(),"maxBytes":max_bytes,
        "results":rows,"matchCount":counts,"resultCount":result_count,"returnedBytes":0,
        "uniqueFileCount":files_with_hits.len(),"truncated":truncated,
        "next":next
    }});
    if serde_json::to_vec(&result).map_err(|_| REFUSED)?.len() > MAX_REPLY_BYTES {
        return Err(REFUSED);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    // A horizontal tab is a literal, within-line byte. Other control
    // characters remain excluded even between ordinary characters.
    #[test]
    fn horizontal_tab_terms_can_select_exact_fields_without_widening_grants() {
        assert_eq!(
            checked_pattern(&json!("red\tblue"), false),
            Some("red\tblue")
        );
        assert_eq!(checked_pattern(&json!("\tBLUE"), true), Some("\tBLUE"));
        for term in [
            "\t",
            " \t \t",
            "red\nblue",
            "red\rblue",
            "red\0blue",
            "red\u{000b}blue",
            "red\u{007f}blue",
            "red\u{0085}blue",
        ] {
            assert_eq!(checked_pattern(&json!(term), false), None, "{term:?}");
        }
    }

    #[test]
    fn one_snapshot_deduplicates_and_clips_each_query_without_reordering() {
        let req = json!({"workspace":"owned","action":"text","mode":"compact","fixed":true,"glob":"a.txt","queries":["a","b","a"],"maxResults":1});
        let grant = BTreeSet::from(["a.txt".to_owned()]);
        let reply = call(req.as_object().unwrap(), "owned", &grant, |path, _| {
            assert_eq!(path, "a.txt");
            Ok(b"a b\n a \r\n".to_vec())
        })
        .unwrap();
        let sc = &reply["structuredContent"];
        assert_eq!(sc["queries"], json!(["a", "b"]));
        assert_eq!(sc["resultCount"], 1);
        assert_eq!(sc["matchCount"], 3);
        assert_eq!(sc["results"][1]["matches"], json!([]));
        assert_eq!(sc["results"][1]["contextTruncated"], true);
        let mut malformed = req;
        malformed["queries"][1] = json!(" \u{feff} ");
        assert_eq!(
            call(
                malformed.as_object().unwrap(),
                "owned",
                &grant,
                |_, _| panic!("invalid requests must not read")
            ),
            Err(REFUSED)
        );
    }

    fn scoped_args() -> Value {
        json!({"workspace":"owned","action":"text","mode":"compact","fixed":true,"queries":["common","beta","common"]})
    }

    #[test]
    fn omitted_glob_uses_the_only_portable_stored_label_and_does_not_invent_a_selector() {
        let grant = BTreeSet::from(["docs/notes.txt".to_owned()]);
        let mut opened = 0;
        let r = call(
            scoped_args().as_object().unwrap(),
            "owned",
            &grant,
            |label, remaining| {
                assert_eq!(label, "docs/notes.txt");
                opened += 1;
                let bytes = b"beta first\r\ncommon later\r\nbeta and common\r\n";
                *remaining -= bytes.len() as u64;
                Ok(bytes.to_vec())
            },
        )
        .unwrap();
        assert_eq!(opened, 1);
        let sc = &r["structuredContent"];
        assert_eq!(sc["queries"], json!(["common", "beta"]));
        assert_eq!(sc["results"][0]["matches"][0]["line"], 2);
        assert_eq!(sc["results"][1]["matches"][0]["line"], 1);
        assert!(
            sc["results"]
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r.get("glob").is_none())
        );
    }

    #[test]
    fn multi_file_search_keeps_query_path_and_line_order_then_reads_requested_ranges() {
        let tmp = tempfile::tempdir().unwrap();
        let write = |p, bytes: &str| std::fs::write(tmp.path().join(p), bytes).unwrap();
        write("a.rs", "common alpha\nnot a hit\ncommon at three\n");
        write("b.rs", "beta here\ncommon at two\n");
        write("outside.rs", "common must not appear\n");
        let cfg = json!({"workspaces":{"owned":{"path":tmp.path()}}});
        let grant =
            crate::repo_read::ReadGrant::new(&cfg, "owned", vec!["b.rs".into(), "a.rs".into()])
                .unwrap();
        let schema = grant.released_search_tool(false);
        assert_eq!(schema["inputSchema"]["properties"]["paths"], Value::Null);
        assert_eq!(
            schema["inputSchema"]["properties"]["queries"]["maxItems"],
            8
        );
        assert_eq!(
            grant.released_search_tool(true),
            crate::released_search::tool()
        );
        let request = scoped_args();
        assert_eq!(
            grant.released_search(request.as_object().unwrap(), true),
            Err(REFUSED)
        );
        let reply = grant
            .released_search(request.as_object().unwrap(), false)
            .unwrap();
        let hits = &reply["structuredContent"]["results"];
        assert_eq!(
            reply["structuredContent"]["queries"],
            json!(["common", "beta"])
        );
        assert_eq!(reply["structuredContent"]["uniqueFileCount"], 2);
        assert_eq!(reply["structuredContent"]["returnedBytes"], 0);
        assert_eq!(
            hits[0]["matches"],
            json!([
                {"path":"a.rs","line":1,"text":"common alpha"},
                {"path":"a.rs","line":3,"text":"common at three"},
                {"path":"b.rs","line":2,"text":"common at two"}
            ])
        );
        assert_eq!(
            hits[1]["matches"],
            json!([{"path":"b.rs","line":1,"text":"beta here"}])
        );
        assert_eq!(hits[0]["glob"], Value::Null);
        assert_eq!(reply["structuredContent"]["next"], TAGGED_NEXT);
        let retained = [
            &hits[1]["matches"][0],
            &hits[0]["matches"][1],
            &hits[0]["matches"][0],
        ];
        let ranges = retained
            .into_iter()
            .map(|h| json!({"path":h["path"],"startLine":h["line"],"endLine":h["line"]}))
            .collect::<Vec<_>>();
        let read_args =
            json!({"workspace":"owned","ranges":ranges,"maxBytes":1000,"guidanceMode":"none"});
        let read = grant
            .released_read(read_args.as_object().unwrap(), false)
            .unwrap();
        let items = &read["structuredContent"]["items"];
        assert_eq!(items.as_array().unwrap().len(), 3);
        assert_eq!(
            [&items[0]["path"], &items[1]["path"], &items[2]["path"]],
            ["b.rs", "a.rs", "a.rs"]
        );
        assert_eq!(
            items[0]["content"].as_str().unwrap().trim_end(),
            "beta here"
        );
        assert_eq!(
            items[1]["content"].as_str().unwrap().trim_end(),
            "common at three"
        );
        assert_eq!(
            items[2]["content"].as_str().unwrap().trim_end(),
            "common alpha"
        );
        std::fs::remove_file(tmp.path().join("b.rs")).unwrap();
        std::os::unix::fs::symlink("outside.rs", tmp.path().join("b.rs")).unwrap();
        assert_eq!(
            grant.released_search(request.as_object().unwrap(), false),
            Err(REFUSED)
        );
    }

    #[test]
    fn scoped_budget_never_reopens_or_emits_hits_after_shared_bytes_run_out() {
        let grant = BTreeSet::from(["a.rs".into(), "b.rs".into()]);
        let body = format!("common beta {}\n", "x".repeat(378)).repeat(5);
        let mut req = scoped_args();
        req["maxBytes"] = json!(1000);
        let mut reads = Vec::new();
        let r = call(req.as_object().unwrap(), "owned", &grant, |path, _| {
            reads.push(path.to_owned());
            Ok(body.as_bytes().to_vec())
        })
        .unwrap();
        assert_eq!(reads, ["a.rs", "b.rs"]);
        let sc = &r["structuredContent"];
        assert_eq!(sc["resultCount"], 2);
        assert_eq!(sc["uniqueFileCount"], 1);
        assert_eq!(sc["results"][1]["matches"], json!([]));
        assert_eq!(sc["truncated"], true);
        let bytes: usize = sc["results"][0]["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| serde_json::to_vec(h).unwrap().len())
            .sum();
        assert!(bytes <= 1000);
        assert_eq!(sc["next"], ENCODED_LIMIT_NEXT);
        req["maxResults"] = json!(1);
        let r = call(req.as_object().unwrap(), "owned", &grant, |_, _| {
            Ok(body.as_bytes().to_vec())
        })
        .unwrap();
        assert_eq!(r["structuredContent"]["resultCount"], 1);
        assert_eq!(r["structuredContent"]["results"][1]["matches"], json!([]));
        assert_eq!(r["structuredContent"]["truncated"], true);
    }

    #[test]
    fn batch_exact_member_reads_one_stored_label_and_withholds_nonportable_or_ambiguous_selectors()
    {
        let good = BTreeSet::from(["docs/note.txt".into(), "docs/other.txt".into()]);
        let mut req = scoped_args();
        req["glob"] = json!("docs/note.txt");
        let mut opened = Vec::new();
        let body = b"common content\nbeta note\n";
        let result = call(
            req.as_object().unwrap(),
            "owned",
            &good,
            |path, remaining| {
                opened.push(path.to_string());
                assert_eq!(path, "docs/note.txt");
                *remaining -= body.len() as u64;
                Ok(body.to_vec())
            },
        )
        .unwrap();
        assert_eq!(opened, ["docs/note.txt"]);
        let sc = &result["structuredContent"];
        assert_eq!(sc["queries"], json!(["common", "beta"]));
        assert_eq!(sc["results"][0]["glob"], "docs/note.txt");
        assert_eq!(sc["results"][1]["matches"][0]["line"], 2);
        assert_eq!(sc["uniqueFileCount"], 1);
        for (selector, extra) in [
            ("docs/", "a.rs"),
            ("docs/**", "a.rs"),
            ("../docs/note.txt", "a.rs"),
            ("docs/NOTE.txt", "a.rs"),
            ("docs/note.txt", "docs/NOTE.txt"),
            ("a/NUL.txt", "a/NUL.txt"),
            (".hidden/a.txt", ".hidden/a.txt"),
            ("private.pem", "private.pem"),
            ("docs/note.txt", "docs/note.txt."),
        ] {
            let mut paths = good.clone();
            paths.insert(extra.into());
            req["glob"] = json!(selector);
            assert_eq!(
                call(req.as_object().unwrap(), "owned", &paths, |_, _| panic!(
                    "invalid selection read"
                )),
                Err(REFUSED)
            );
        }
    }

    #[test]
    fn malformed_scope_or_unsafe_grant_rejected_before_any_read() {
        let good = BTreeSet::from(["a.rs".into(), "b.rs".into()]);
        let mut req = scoped_args();
        for g in [
            BTreeSet::from(["a.rs".into(), ".env".into()]),
            BTreeSet::from(["a.rs".into(), "*.rs".into()]),
            BTreeSet::new(),
            BTreeSet::from(["docs/.private.txt".into()]),
            BTreeSet::from(["docs/NUL.txt".into()]),
            BTreeSet::from(["docs/notes.txt.".into()]),
            (0..9).map(|n| format!("{n}.rs")).collect(),
        ] {
            assert!(!multi_available(&g));
            assert_eq!(
                call(req.as_object().unwrap(), "owned", &g, |_, _| panic!(
                    "unsafe scope must not read"
                )),
                Err(REFUSED)
            );
        }
        for (field, value) in [
            ("glob", json!("*")),
            ("glob", json!("not-granted.rs")),
            ("paths", json!(["a.rs", "b.rs"])),
            ("root", json!("/")),
        ] {
            req[field] = value;
            assert_eq!(
                call(req.as_object().unwrap(), "owned", &good, |_, _| panic!(
                    "unsupported selector must not read"
                )),
                Err(REFUSED)
            );
            req.as_object_mut().unwrap().remove(field);
        }
        req["ignoreCase"] = json!(true);
        assert_eq!(
            call(req.as_object().unwrap(), "owned", &good, |path, _| Ok(
                if path == "a.rs" {
                    b"COMMON\n".to_vec()
                } else {
                    "beta é\n".as_bytes().to_vec()
                }
            )),
            Err(REFUSED)
        );
    }
}
