//! Projection of immutable, explicitly granted labels, not a filesystem reader.
//! The tagged readDirectory shape is type/path/files/fileCount/skipped/truncated.
//! Without a directory grant we cannot establish existence, type, readability,
//! repository collection policy, or actual directory completeness.
use super::{MAX_PATHS, REFUSED, ordinary};
use serde_json::{Value, json};
use std::{cmp::Ordering, collections::BTreeSet};

pub fn eligible_label(path: &str) -> bool {
    ordinary(path)
        && path.split('/').all(|part| {
            // The release walker tests sensitive directory names as well as
            // file names. Do not surface even a named descendant if a parent
            // component would itself be a protected label.
            ordinary(part)
                && part == part.trim()
                && !part.contains(['*', '?', '[', ']'])
                && !part
                    .chars()
                    .any(|c| matches!(c, '\u{200b}'..='\u{200d}' | '\u{feff}'))
                && !matches!(
                    part.to_ascii_lowercase().as_str(),
                    ".relai"
                        | ".rel-ai-mcp"
                        | ".rel-ai-mcp-state"
                        | ".codex"
                        | ".codex-plugin"
                        | ".agents"
                        | ".claude"
                        | ".superpowers"
                )
        })
}

pub(super) fn entry_limit(value: Option<&Value>) -> Option<usize> {
    // The threshold is independent for each directory. The stock walker
    // stops when its integer count reaches or exceeds a fractional limit.
    value
        .map(Value::as_f64)
        .unwrap_or(Some(1000.0))
        .filter(|n| (1.0..=20_000.0).contains(n))
        .map(|n| n.ceil() as usize)
}

// A narrow domain of the tagged default English collation. Keep the
// previously selected order for other component spellings.
fn portable_components(label: &str) -> bool {
    label.split('/').all(|component| {
        // A single leading dot is ordinary for already-admitted labels
        // such as .editorconfig and .well-known; double dots still fall back.
        component
            .strip_prefix('.')
            .unwrap_or(component)
            .split('.')
            // Restrict punctuation to dot-separated, nonempty segments;
            // other labels keep their existing ordering.
            .all(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            })
    })
}

fn display_order(left: &str, right: &str) -> Ordering {
    // Compare each path component, not the whole slash-joined label:
    // stock lists sorted siblings depth-first. Lowercase sorts first
    // when primary ASCII-letter/digit/dot ordering ties.
    fn primary(c: u8) -> u8 {
        match c {
            b'_' => 0,
            b'-' => 1,
            b'.' => 2,
            other => other.to_ascii_lowercase(),
        }
    }

    let mut left = left.split('/');
    let mut right = right.split('/');
    loop {
        match (left.next(), right.next()) {
            (Some(a), Some(b)) => {
                let order = a
                    .bytes()
                    .map(primary)
                    .cmp(b.bytes().map(primary))
                    .then_with(|| b.cmp(a));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (None, None) => return Ordering::Equal,
        }
    }
}

pub(super) fn project(
    granted: &BTreeSet<String>,
    directory: &str,
    limit: usize,
) -> Result<Value, &'static str> {
    if !(1..=MAX_PATHS).contains(&granted.len()) || !eligible_label(directory) {
        return Err(REFUSED);
    }
    let prefix = format!("{directory}/");
    let mut members = granted
        .iter()
        .map(String::as_str)
        .filter(|p| p.starts_with(&prefix) && eligible_label(p));
    let mut files: Vec<_> = members.by_ref().take(limit).collect();
    if files.is_empty() {
        // Unknown, out-of-scope and protected-only prefixes are indistinguishable.
        return Err(REFUSED);
    }
    let truncated = members.next().is_some();
    let count = files.len();
    // Sort only an exhaustive selection strictly below its label cap, and
    // only already selected labels. This cannot alter admission, membership,
    // response byte size, observation, or what a bounded prefix reveals.
    if count < limit && !truncated && files.iter().all(|label| portable_components(label)) {
        files.sort_unstable_by(|left, right| display_order(left, right));
    }
    // This item intentionally describes labels, not live files or a full tree.
    // Absence from this reply gives no information about an ungranted file.
    Ok(json!({
        "type":"directory","path":directory,"files":files,"fileCount":count,
        "skipped":[],"truncated":truncated,"coverage":"explicitFileGrantLabels",
        "complete":false,"notInspected":["directoryContents","fileType","fileContents","workspaceCollectionPolicy"]
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handler::call;

    fn fixture() -> BTreeSet<String> {
        [
            "src/README",
            "src/a.rs",
            "src/nest/ü.ts",
            "src-old/other.ts",
            "src/.aws/config",
            "src/.env",
            "src/credentials.local/hidden.rs",
            "src/secret.key",
            "src/.relai/metadata.json",
            "src/.REL-AI-MCP-STATE/state.json",
            "src/.codex/sessions/label.txt",
            "src/.agents/skills/local.txt",
            "src/invisible\u{200b}/hidden.rs",
            "src/spoof\u{202e}/hidden.rs",
            "docs/notes.md",
        ]
        .into_iter()
        .map(str::to_string)
        .collect()
    }

    fn run(args: &Value, scope: &BTreeSet<String>, connector: bool) -> Result<Value, &'static str> {
        call(args.as_object().unwrap(), "demo", scope, connector, |_| {
            panic!("A directory projection or rejected request must not read any file.")
        })
    }

    #[test]
    fn lists_recursive_grant_labels_only_without_filesystem_access() {
        let grant = fixture();
        let r = run(
            &json!({"workspace":"demo","paths":["src"],"asResource":false,"guidanceMode":"none"}),
            &grant,
            false,
        )
        .unwrap();
        assert_eq!(r["isError"], false);
        let payload = &r["structuredContent"];
        let item = &payload["items"][0];
        assert_eq!(
            item["files"],
            json!(["src/README", "src/a.rs", "src/nest/ü.ts"])
        );
        assert_eq!(item["fileCount"], 3);
        assert_eq!(item["truncated"], false);
        assert_eq!(item["complete"], false);
        assert_eq!(item["coverage"], "explicitFileGrantLabels");
        assert_eq!(item["type"], "directory");
        assert_eq!(item["path"], "src");
        assert_eq!(item["skipped"], json!([]));
        assert!(payload.get("truncated").is_none());
        assert!(item.get("content").is_none());
        let nested = run(
            &json!({"workspace":"demo","paths":["src/nest"]}),
            &grant,
            false,
        )
        .unwrap();
        assert_eq!(
            nested["structuredContent"]["items"][0]["files"],
            json!(["src/nest/ü.ts"])
        );
    }

    #[test]
    fn connector_denies_directory_projection_even_when_descendants_are_granted() {
        let grant = fixture();
        for args in [
            json!({"workspace":"demo","paths":["src"]}),
            json!({"workspace":"demo","paths":["src"],"maxEntries":1}),
        ] {
            assert_eq!(run(&args, &grant, true), Err(REFUSED));
        }
    }

    #[test]
    fn limits_only_authorized_labels_and_does_not_signal_hidden_siblings() {
        let grant = fixture();
        for (n, count, clipped) in [
            (1.0, 1, true),
            (1.5, 2, true),
            (3.0, 3, false),
            (20_000.0, 3, false),
        ] {
            let r = run(
                &json!({"workspace":"demo","paths":["src"],"maxEntries":n}),
                &grant,
                false,
            )
            .unwrap();
            let payload = &r["structuredContent"];
            assert_eq!(payload["items"][0]["fileCount"], count);
            assert_eq!(payload["items"][0]["truncated"], clipped);
            assert_eq!(payload.get("truncated").is_some(), clipped);
        }
        let visible = BTreeSet::from([
            "src/README".into(),
            "src/a.rs".into(),
            "src/nest/ü.ts".into(),
        ]);
        let args = json!({"workspace":"demo","paths":["src"]});
        assert_eq!(run(&args, &visible, false), run(&args, &grant, false));
    }

    #[test]
    fn denies_directory_ranges_roots_false_prefixes_and_bad_fields_before_io() {
        let grant = fixture();
        for bad in [
            json!({"workspace":"demo","paths":["sr"]}),
            json!({"workspace":"demo","paths":["src/.aws"]}),
            json!({"workspace":"demo","paths":["src/credentials.local"]}),
            json!({"workspace":"demo","paths":["src/.relai"]}),
            json!({"workspace":"demo","paths":["src/.codex"]}),
            json!({"workspace":"demo","paths":["src/spoof\u{202e}"]}),
            json!({"workspace":"demo","paths":["src/a"]}),
            json!({"workspace":"demo","paths":["."]}),
            json!({"workspace":"demo","paths":["/src"]}),
            json!({"workspace":"demo","paths":["src/"]}),
            json!({"workspace":"demo","paths":["../src"]}),
            json!({"workspace":"other","paths":["src"]}),
            json!({"workspace":"demo","paths":["docs/notes.md"],"maxEntries":1}),
            json!({"workspace":"demo","paths":["src"],"startLine":1}),
            json!({"workspace":"demo","paths":["src"],"endLine":1}),
            json!({"workspace":"demo","ranges":[{"path":"src","endLine":1}]}),
            json!({"workspace":"demo","paths":["src"],"ranges":[{"path":"docs/notes.md","startLine":1}]}),
            json!({"workspace":"demo","paths":["src"],"root":"/"}),
            json!({"workspace":"demo","paths":["src"],"asResource":true}),
            json!({"workspace":"demo","paths":["src"],"guidanceMode":true}),
            json!({"workspace":"demo","paths":["src"],"maxBytes":"1000"}),
            json!({"workspace":"demo","paths":["src"],"maxEntries":null}),
            json!({"workspace":"demo","paths":["src"],"maxEntries":0}),
            json!({"workspace":"demo","paths":["src"],"maxEntries":"1"}),
            json!({"workspace":"demo","paths":["src"],"maxEntries":20001}),
        ] {
            assert_eq!(run(&bad, &grant, false), Err(REFUSED), "{bad}");
        }
    }

    #[test]
    fn local_mixed_batches_preserve_item_order_and_file_windows() {
        let grant = fixture();
        let args = json!({"workspace":"demo",
            "paths":["docs/notes.md","src","src/README","docs","docs/notes.md","src"],
            "startLine":1,"endLine":1,"maxEntries":1,"guidanceMode":"none",
            "ranges":[{"path":"docs/notes.md","startLine":1},{"path":"docs/notes.md","startLine":2,"endLine":2}]
        });
        let mut opened = Vec::new();
        let wire = call(args.as_object().unwrap(), "demo", &grant, false, |p| {
            assert!(["docs/notes.md", "src/README"].contains(&p));
            opened.push(p.to_owned());
            Ok(b"first\r\nsecond\r\n".to_vec())
        })
        .unwrap();
        let result = &wire["structuredContent"];
        assert_eq!(opened, ["docs/notes.md", "src/README"]);
        assert_eq!(result["requestedCount"], 6);
        assert_eq!(result["returnedCount"], 6);
        assert_eq!(result["truncated"], true);
        assert_eq!(result["skipped"], json!([]));
        assert_eq!(result["items"][0]["content"], "second\r\n");
        assert_eq!(result["items"][2]["content"], "first\r\n");
        assert_eq!(result["items"][4], result["items"][0]);
        assert_eq!(result["items"][5], result["items"][1]);
        assert_eq!(result["items"][1]["files"], json!(["src/README"]));
        assert_eq!(result["items"][1]["truncated"], true);
        assert_eq!(result["items"][3]["files"], json!(["docs/notes.md"]));
        assert_eq!(result["items"][3]["truncated"], false);
        assert!(result["items"][1].get("lineRange").is_none());
        assert!(
            wire["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("not complete or live directory listings")
        );
        assert_eq!(run(&args, &grant, true), Err(REFUSED));
    }

    #[test]
    fn local_mixed_batch_uses_release_partial_for_unavailable_exact_file() {
        let grant = fixture();
        let args = json!({"workspace":"demo","paths":["docs/notes.md","src","docs"]});
        let wire = call(args.as_object().unwrap(), "demo", &grant, false, |p| {
            assert_eq!(p, "docs/notes.md");
            Err("private operating-system error")
        })
        .unwrap();
        let result = &wire["structuredContent"];
        assert_eq!(result["partial"], true);
        assert_eq!(result["requestedCount"], 3);
        assert_eq!(result["returnedCount"], 2);
        assert_eq!(
            result["skipped"],
            json!([{"path":"docs/notes.md","reason":"unavailable"}])
        );
        assert_eq!(result["items"][0]["path"], "src");
        assert_eq!(result["items"][1]["path"], "docs");
        assert!(!wire.to_string().contains("operating-system"));
    }

    #[test]
    fn mixed_batch_failures_never_open_an_earlier_file() {
        let grant = fixture();
        for invalid in [
            json!({"workspace":"demo","paths":["docs/notes.md","src","not-granted"]}),
            json!({"workspace":"demo","paths":["docs/notes.md","src","src/.codex/sessions/label.txt"]}),
            json!({"workspace":"demo","paths":["docs/notes.md","src","src/.env"]}),
            json!({"workspace":"demo","paths":["docs/notes.md","src"],"ranges":[{"path":"src","endLine":1}]}),
            json!({"workspace":"demo","paths":["docs/notes.md","src"],"ranges":[{"path":"ungranted","endLine":1}]}),
            json!({"workspace":"demo","paths":["docs/notes.md","src"],"maxEntries":20001}),
            json!({"workspace":"demo","paths":["src","docs"],"startLine":1}),
        ] {
            assert_eq!(run(&invalid, &grant, false), Err(REFUSED), "{invalid}");
        }
        let many: BTreeSet<_> = (0..99)
            .map(|i| format!("wide/{}/leaf-{i}.rs", "x".repeat(960)))
            .chain(["one.rs".to_owned()])
            .collect();
        let mut request = vec!["one.rs"];
        request.extend(["wide"; 6]);
        let args = json!({"workspace":"demo","paths":request});
        assert_eq!(run(&args, &many, false), Err(REFUSED));
    }

    #[test]
    fn exact_grant_remains_a_leaf_even_if_there_is_a_conflicting_descendant() {
        let grant = BTreeSet::from(["src".into(), "src/other.rs".into()]);
        let args = json!({"workspace":"demo","paths":["src"],"guidanceMode":"none"});
        let mut reads = 0;
        let r = call(args.as_object().unwrap(), "demo", &grant, false, |p| {
            assert_eq!(p, "src");
            reads += 1;
            Ok(b"existing leaf".to_vec())
        })
        .unwrap();
        assert_eq!(reads, 1);
        assert_eq!(r["structuredContent"]["items"][0]["type"], "file");
        assert_eq!(
            r["structuredContent"]["items"][0]["content"],
            "existing leaf"
        );
    }
}
