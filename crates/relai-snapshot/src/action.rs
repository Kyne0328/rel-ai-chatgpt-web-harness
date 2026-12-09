//! Canonical Snapshot projection over independently issued primary file grants.
//! A file grant cannot establish repository-wide counts, policy or Git facts.
//! This module never creates or widens a grant.
use relai_read_action::{ReadGrant, ordinary};
use serde_json::{Map, Value, json};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    io::{self, Read},
};

pub const NAME: &str = "relai_snapshot";
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const PROBE_BYTES: usize = 8_000;
const DEFAULT_ENTRIES: f64 = 3_000.0;
const MAX_ENTRIES: f64 = 20_000.0;
const MAX_GRANTED_FILES: usize = 100;
const MAX_PATH_BYTES: usize = 1_000;
const MAX_RECEIPT_BYTES: usize = 224 * 1024;
const REFUSED: &str = "Snapshot denied or workspace unavailable.";
use crate::{EMPTY_ARRAY_BYTES, MANIFESTS};

// Count the exact serde_json wire bytes without allocating a discarded second
// copy of a receipt. Return an error as soon as the old limit is exceeded.
fn receipt_fits(value: &Value, limit: usize) -> bool {
    struct Remaining(usize);
    impl io::Write for Remaining {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 = self
                .0
                .checked_sub(bytes.len())
                .ok_or(io::ErrorKind::WriteZero)?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Remaining(limit), value).is_ok()
}

fn content_label(path: &str) -> bool {
    // Literal recognized root leaves only, not package-manager configuration,
    // scripts, lockfiles, or a broadened hierarchy search.
    matches!(path, "Cargo.toml" | "go.mod")
}

fn manifest_contents_available(paths: &BTreeSet<String>) -> bool {
    paths.iter().any(|path| content_label(path))
}

/// No catalog row is available without an explicit primary file grant.
/// Directory and secondary Read grants are not Snapshot subjects.
pub fn tool(grant: &ReadGrant, connector: bool) -> Option<Value> {
    let paths = grant.paths();
    if paths.is_empty() {
        return None;
    }
    let mut tool = tool_shape(!connector && manifest_contents_available(paths));
    tool["_meta"]["openai/toolInvocation/invoking"] = json!("Scanning repository…");
    tool["_meta"]["openai/toolInvocation/invoked"] = json!("Repository scanned");
    Some(tool)
}

/// Project only the same stable primary-file descriptors already authorized
/// by Read. The staged connector keeps its existing compact result variant.
pub fn call(
    grant: &ReadGrant,
    owner_config: &Value,
    args: &Map<String, Value>,
    connector: bool,
) -> Result<Value, &'static str> {
    // The host already normalized the startup workspace row. This is a page
    // default, not a capability: never select a row using request arguments,
    // resolve its path, or infer a trusted task/session from its presence.
    let default_entries = owner_config["workspaces"][grant.alias()]["context"]["snapshotMaxFiles"]
        .as_u64()
        .map_or(DEFAULT_ENTRIES, |n| n.clamp(1, MAX_ENTRIES as u64) as f64);
    project(
        args,
        grant.alias(),
        grant.paths(),
        default_entries,
        !connector,
        ordinary,
        |path, capture| {
            #[cfg(target_os = "linux")]
            {
                grant.with_stable_read(path, MAX_FILE_BYTES, |reader, len| {
                    text_prefix(reader, len, capture)
                })
            }
            #[cfg(any(target_os = "macos", windows))]
            {
                let (prefix, len) =
                    grant.read_primary_snapshot_prefix(path, MAX_FILE_BYTES, PROBE_BYTES)?;
                text_prefix(&mut prefix.as_slice(), len, capture)
            }
        },
    )
}

fn tool_shape(manifest_contents: bool) -> Value {
    let mut tool = json!({
        "name":NAME,"title":"Workspace Snapshot",
        "description":"Read-only inventory of explicitly granted files, with available top-level manifest names and project hints. It does not scan the workspace or report Git status, command discovery, source bytes or repository-wide totals.",
        "inputSchema":{"type":"object","required":["workspace"],"additionalProperties":false,
            "properties":{
                "workspace":{"type":"string"},
                "maxEntries":{"type":"number","minimum":1,"maximum":20_000},
                "includeFiles":{"type":"boolean"}
            }},
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
    });
    if manifest_contents {
        tool["description"] = json!(
            "Read-only inventory of explicitly granted files, with top-level manifest names and project hints. With includeFiles:true, local stdio can also return exact ordinary UTF-8 contents (at most 8,000 bytes each) of granted Cargo.toml or go.mod shown in this list. No scanning, Git status, command discovery, other source bytes or full-workspace totals."
        );
    }
    tool
}

struct Probe {
    text: bool,
    contents: Option<String>,
}

/// Use exactly the old probe budget. The already-read prefix becomes content
/// only when it contains the whole selected ordinary text manifest. The
/// caller still rejects link, descriptor or metadata instability.
fn text_prefix(reader: &mut dyn Read, len: u64, capture: bool) -> io::Result<Probe> {
    let lower = len.min(PROBE_BYTES as u64) as usize;
    let mut probe = [0; PROBE_BYTES];
    reader.read_exact(&mut probe[..lower])?;
    let bytes = &probe[..lower];
    let text = !bytes.contains(&0);
    let contents = if capture && text && len == lower as u64 {
        crate::manifest::strict_granted(bytes).map(str::to_owned)
    } else {
        None
    };
    Ok(Probe { text, contents })
}

fn display_cmp(left: &str, right: &str, weight: fn(u8) -> u8) -> Ordering {
    fn key_order(l: &str, r: &str, weight: fn(u8) -> u8) -> Ordering {
        l.bytes()
            .map(weight)
            .cmp(r.bytes().map(weight))
            .then_with(|| r.cmp(l))
    }
    let mut l = left.split('/');
    let mut r = right.split('/');
    loop {
        match (l.next(), r.next()) {
            (Some(a), Some(b)) => {
                let ord = key_order(a, b, weight);
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (None, None) => return Ordering::Equal,
        }
    }
}

fn with_local_reporting(mut wire: Value, local_stdio: bool, show_flow: bool) -> Value {
    if !local_stdio {
        return wire;
    }
    if show_flow {
        add_local_report(
            &mut wire,
            "recommendedFlow",
            json!([
                "Use the minimum tool calls needed",
                "relai_search when the code location is unknown",
                "relai_read only when a wider range or complete file is needed"
            ]),
        );
    }
    // Never displace previously fitting advice with the new metadata.
    // The exact-grant budget is used directly, without a policy multiplier.
    add_local_report(&mut wire, "budgetMultiplied", json!(false));
    wire
}

// Reporting must not crowd out a receipt, or change whether a manifest body
// fits its existing bound.
fn add_local_report(wire: &mut Value, key: &str, value: Value) {
    wire["structuredContent"][key] = value;
    if !receipt_fits(wire, MAX_RECEIPT_BYTES) {
        wire["structuredContent"]
            .as_object_mut()
            .expect("Snapshot output object")
            .remove(key);
    }
}

// The 1.3.0 connector serializes the longest prefix that fits the list
// budget, including quotes, JSON escaping, commas and array brackets.
// Truncating the response must not change which granted files were observed.
fn connector_file_list_len(files: &[&str]) -> usize {
    let mut used = EMPTY_ARRAY_BYTES;
    files
        .iter()
        .take_while(|path| {
            let encoded = serde_json::to_string(path)
                .expect("string serializes")
                .len();
            let Some(next) = u32::try_from(encoded)
                .ok()
                .and_then(|bytes| crate::offer(used, bytes))
            else {
                return false;
            };
            used = next;
            true
        })
        .count()
}

fn project(
    args: &Map<String, Value>,
    alias: &str,
    paths: &BTreeSet<String>,
    default_entries: f64,
    local_stdio: bool,
    eligible: impl Fn(&str) -> bool,
    mut observe: impl FnMut(&str, bool) -> io::Result<Probe>,
) -> Result<Value, &'static str> {
    if args
        .keys()
        .any(|key| !matches!(key.as_str(), "workspace" | "includeFiles" | "maxEntries"))
        || args.get("workspace").and_then(Value::as_str) != Some(alias)
        || paths.is_empty()
        || paths.len() > MAX_GRANTED_FILES
    {
        return Err(REFUSED);
    }
    let include_files = args
        .get("includeFiles")
        .map(Value::as_bool)
        .unwrap_or(Some(false))
        .ok_or(REFUSED)?;
    let effective = args
        .get("maxEntries")
        .map(Value::as_f64)
        .unwrap_or(Some(default_entries))
        .filter(|v| (1.0..=MAX_ENTRIES).contains(v))
        .ok_or(REFUSED)?;
    let limit = effective.ceil() as usize;
    let allowed = |path: &str| path.len() <= MAX_PATH_BYTES && eligible(path);
    let mut candidates: Vec<_> = paths
        .iter()
        .map(String::as_str)
        .filter(|p| allowed(p))
        .collect();
    candidates.sort_unstable_by(|left, right| display_cmp(left, right, |b| b.to_ascii_lowercase()));
    let protected_count = paths.len() - candidates.len();

    let mut observed = BTreeMap::<&str, Option<bool>>::new();
    let mut contents = Map::new();
    let mut observe_once = |p, capture: bool| {
        *observed.entry(p).or_insert_with(|| {
            let probe = observe(p, capture).ok()?;
            if capture
                && probe.text
                && let Some(body) = probe.contents
            {
                contents.insert(p.to_owned(), json!(body));
            }
            Some(probe.text)
        })
    };
    let mut files = Vec::new();
    let mut skipped = Vec::new();
    let mut checked_count = 0;
    let mut unavailable = 0;
    for &path in &candidates {
        if files.len() == limit {
            break;
        }
        checked_count += 1;
        let capture = local_stdio && include_files && content_label(path);
        match observe_once(path, capture) {
            Some(true) => files.push(path),
            Some(false) => skipped.push(json!({"path":path,"reason":"binary-looking file"})),
            None => unavailable += 1,
        }
    }
    // Release reports manifest names independent of visible tree budget.
    // Only an exact already-granted, successfully observed candidate qualifies.
    let mut manifest_bits = 0;
    let manifests: Vec<_> = MANIFESTS
        .iter()
        .enumerate()
        .filter_map(|(i, &p)| {
            if paths.contains(p) && allowed(p) && observe_once(p, false) == Some(true) {
                manifest_bits |= 1 << i;
                Some(p)
            } else {
                None
            }
        })
        .collect();
    let hints: Vec<_> = crate::hints(manifest_bits).collect();

    // Coverage qualifies all counts, whether or not includeFiles is set.
    // Do not output empty placeholders for unobserved global release facts.
    let count = files.len();
    // Search is not available on every platform which supports Snapshot.
    let show_flow = cfg!(target_os = "linux") && local_stdio && include_files && count != 0;
    let manifest_checked_outside_list = observed.len() - checked_count;
    let mut out = json!({
        "ok":true,"workspace":alias,"coverage":"explicitFileGrant",
        "fileCount":count,"effectiveMaxEntries":effective,"truncated":count==limit,
        "grantedFiles":paths.len(),"checkedFiles":checked_count,
        "additionalManifestsChecked":manifest_checked_outside_list,
        "unavailableFiles":unavailable,"omittedGrantedPaths":protected_count,
        "manifests":manifests,"hints":hints,
        "notInspected":["workspaceTree","workspaceCollectionPolicy","workspaceSources",
            "git","commandDiscovery","manifestContents","instructions","skills","operationJournal"]
    });
    // Determine any connector omission before presentation sorting. A full
    // permutation has the same JSON byte length, so a fully returned page
    // stays within budget. Never reselect or reorder a truncated prefix.
    let wire_count = if !local_stdio && include_files {
        connector_file_list_len(&files)
    } else {
        count
    };
    // A known binary skip is not a missing observation. When every grant
    // was checked and no probe failed, reorder just the readable projection.
    // Incomplete and truncated pages keep their original selection and order.
    let all_grants_observed = checked_count == paths.len() && unavailable == 0;
    if include_files
        && all_grants_observed
        && count < limit
        && wire_count == count
        && files.iter().all(|p| {
            // Use only reviewed ASCII marks on the existing display labels.
            // Apostrophes/parentheses extend local stdio only, not HTTP.
            p.bytes().all(|b| {
                b.is_ascii_alphanumeric()
                    || matches!(b, b'_' | b'-' | b'.' | b'/' | b' ')
                    || (local_stdio && matches!(b, b'\'' | b'(' | b')'))
            }) && p
                .split('/')
                .all(|part| !part.starts_with(' ') && !part.ends_with(' '))
        })
    {
        files.sort_unstable_by(|a, b| {
            display_cmp(a, b, |byte| match byte {
                b' ' => 0,
                b'_' => 1,
                b'-' => 2,
                b'.' => 3,
                b'\'' => 4,
                b'(' => 5,
                b')' => 6,
                _ => byte.to_ascii_lowercase(),
            })
        });
    }
    if local_stdio {
        out["skipped"] = json!(skipped);
        if include_files {
            out["files"] = json!(files);
        }
    } else {
        // The released connector compacts observed skips to a count. Keep
        // it grant-scoped; unavailable and omitted labels stay distinct.
        out["skippedCount"] = json!(skipped.len());
        // The released connector compact result omits empty manifest and
        // project hint arrays. Local stdio keeps those arrays.
        if manifests.is_empty() || hints.is_empty() {
            let scoped = out.as_object_mut().expect("Snapshot output object");
            for (empty, key) in [
                (manifests.is_empty(), "manifests"),
                (hints.is_empty(), "hints"),
            ] {
                if empty {
                    scoped.remove(key);
                }
            }
        }
        // As in the release, a count of omitted file labels is about the
        // response limit, never about ungranted or unobserved workspace paths.
        out["omittedFiles"] = json!(0);
        if include_files {
            let returned = wire_count;
            let page = crate::page(count as u32, returned as u32, count == limit)
                .expect("wire prefix is a subset of the bounded observed files");
            let omitted = page.omitted;
            out["truncated"] = json!(page.truncated);
            out["returnedFileCount"] = json!(returned);
            out["omittedFiles"] = json!(omitted);
            if returned > 0 {
                out["files"] = json!(&files[..returned]);
            }
            if omitted > 0 {
                out["next"] = json!(
                    "Use relai_search or targeted relai_read calls for omitted repository paths."
                );
            }
        }
    }
    let wire = |payload| {
        json!({
            "content":[{"type":"text","text":format!("Found {count} readable candidates in the explicit file grant. This is not a full workspace inventory.")}],
            "structuredContent":payload,"isError":false
        })
    };
    let fits = |v: &Value| receipt_fits(v, MAX_RECEIPT_BYTES);
    if !contents.is_empty() {
        let mut scoped = out.clone();
        scoped["manifestContents"] = Value::Object(contents);
        scoped["manifestContentCoverage"] = json!("explicitViewedOrdinaryTopLevelManifests");
        scoped["manifestContentsComplete"] = json!(false);
        scoped["notInspected"] = json!([
            "workspaceTree",
            "workspaceCollectionPolicy",
            "workspaceSources",
            "git",
            "commandDiscovery",
            "otherManifestContents",
            "instructions",
            "skills",
            "operationJournal"
        ]);
        let expanded = wire(scoped);
        if fits(&expanded) {
            return Ok(with_local_reporting(expanded, local_stdio, show_flow));
        }
    }
    let wire = wire(out);
    if !fits(&wire) {
        return Err(REFUSED);
    }
    Ok(with_local_reporting(wire, local_stdio, show_flow))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inner(value: &Value) -> &Map<String, Value> {
        value.as_object().unwrap()
    }
    fn paths(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|s| (*s).to_owned()).collect()
    }
    #[test]
    fn read_flow_is_local_nonempty_and_discarded_before_original_receipt() {
        let grants = paths(&["a.txt"]);
        for (local, include, bytes, show) in [
            (true, true, b"x", true),
            (false, true, b"x", false),
            (true, false, b"x", false),
            (true, true, b"\0", false),
        ] {
            let value = project(
                inner(&json!({"workspace":"w","includeFiles":include})),
                "w",
                &grants,
                DEFAULT_ENTRIES,
                local,
                |_| true,
                |_, capture| {
                    assert!(!capture);
                    text_prefix(&mut &bytes[..], 1, false)
                },
            )
            .unwrap();
            let payload = &value["structuredContent"];
            assert_eq!(
                payload.get("budgetMultiplied"),
                if local {
                    Some(&Value::Bool(false))
                } else {
                    None
                }
            );
            let advice = payload.get("recommendedFlow");
            assert_eq!(advice.is_some(), cfg!(target_os = "linux") && show);
            if let Some(advice) = advice {
                let items = advice.as_array().unwrap();
                assert_eq!(items.len(), 3);
                assert_eq!(items[1], "relai_search when the code location is unknown");
                assert_eq!(
                    items[2],
                    "relai_read only when a wider range or complete file is needed"
                );
            }
        }
        let empty = json!({"structuredContent":{"observation":""}});
        let overhead = serde_json::to_vec(&empty).unwrap().len();
        let padded = |room| json!({"structuredContent":{"observation":"x".repeat(MAX_RECEIPT_BYTES - overhead - room)}});
        let full = padded(1);
        assert_eq!(with_local_reporting(full.clone(), true, true), full);
        let almost_full = padded(40);
        let budget_only = with_local_reporting(almost_full.clone(), true, true);
        assert_eq!(budget_only["structuredContent"]["budgetMultiplied"], false);
        assert!(
            budget_only["structuredContent"]
                .get("recommendedFlow")
                .is_none()
        );
        assert_eq!(
            budget_only["structuredContent"]["observation"],
            almost_full["structuredContent"]["observation"]
        );
        let advice =
            with_local_reporting(empty.clone(), true, true)["structuredContent"]["recommendedFlow"]
                .clone();
        let mut example = empty;
        example["structuredContent"]["recommendedFlow"] = advice.clone();
        let needed = serde_json::to_vec(&example).unwrap().len() - overhead;
        let just_fits_advice = padded(needed);
        let advice_only = with_local_reporting(just_fits_advice, true, true);
        assert_eq!(advice_only["structuredContent"]["recommendedFlow"], advice);
        assert!(
            advice_only["structuredContent"]
                .get("budgetMultiplied")
                .is_none()
        );
    }

    #[test]
    fn limits_tree_without_widening_manifest_observations() {
        let granted = paths(&[
            "Cargo.toml",
            "docs/a.txt",
            "package.json",
            "readme.md",
            ".env.hidden",
        ]);
        let mut checked = Vec::new();
        let value = project(
            inner(&json!({"workspace":"w","includeFiles":true,"maxEntries":1})),
            "w",
            &granted,
            DEFAULT_ENTRIES,
            false,
            |p| !p.starts_with(".env"),
            |p, _| {
                checked.push(p.to_owned());
                Ok(Probe {
                    text: true,
                    contents: None,
                })
            },
        )
        .unwrap();
        let value = &value["structuredContent"];
        assert_eq!(value["files"], json!(["Cargo.toml"]));
        assert_eq!(value["manifests"], json!(["package.json", "Cargo.toml"]));
        assert_eq!(value["truncated"], true);
        assert_eq!(value["additionalManifestsChecked"], 1);
        assert_eq!(checked, ["Cargo.toml", "package.json"]);
        assert!(!value.to_string().contains(".env"));
    }

    #[test]
    fn only_a_complete_uncapped_fully_returned_list_reorders_observed_portable_names() {
        let old = ["file-1.txt", "file.1.txt", "file_1.txt", "z.txt"];
        let granted = paths(&old);
        for (local, cap, failing, expected) in [
            (true, 5, false, vec![old[2], old[0], old[1], old[3]]),
            (true, 4, false, old.to_vec()),
            (true, 2, false, old[..2].to_vec()),
            (false, 5, false, vec![old[2], old[0], old[1], old[3]]),
            (false, 4, false, old.to_vec()),
            (false, 2, false, old[..2].to_vec()),
            (false, 5, true, old[..3].to_vec()),
            (true, 5, true, old[..3].to_vec()),
        ] {
            let mut seen = Vec::new();
            let value = project(
                inner(&json!({"workspace":"w","includeFiles":true,"maxEntries":cap})),
                "w",
                &granted,
                DEFAULT_ENTRIES,
                local,
                |_| true,
                |path, capture| {
                    seen.push(path.to_owned());
                    assert!(!capture);
                    if failing && path == "z.txt" {
                        return Err(io::Error::other("unavailable"));
                    }
                    text_prefix(&mut &b"x"[..], 1, false)
                },
            )
            .unwrap();
            assert_eq!(seen, old[..cap.min(old.len())]);
            assert_eq!(value["structuredContent"]["files"], json!(expected));
        }
    }

    #[test]
    fn numeric_fraction_and_unavailable_are_not_claimed_as_files() {
        let granted = paths(&["a.dat", "b.py", "c.rs", "z.txt"]);
        let value = project(
            inner(&json!({"workspace":"w","includeFiles":true,"maxEntries":1.5})),
            "w",
            &granted,
            DEFAULT_ENTRIES,
            false,
            |_| true,
            |p, _| match p {
                "a.dat" => Ok(Probe {
                    text: false,
                    contents: None,
                }),
                "b.py" => Err(io::Error::other("private detail")),
                _ => Ok(Probe {
                    text: true,
                    contents: None,
                }),
            },
        )
        .unwrap();
        let value = &value["structuredContent"];
        assert_eq!(value["files"], json!(["c.rs", "z.txt"]));
        assert_eq!(value["fileCount"], 2);
        assert_eq!(value["unavailableFiles"], 1);
        assert_eq!(value["effectiveMaxEntries"], 1.5);
        assert_eq!(value["skippedCount"], 1);
        assert!(value.get("skipped").is_none());
        assert!(!value.to_string().contains("a.dat"));
        assert!(!value.to_string().contains("private detail"));
        assert!(!value.to_string().contains("b.py"));
    }

    #[test]
    fn connector_reports_only_actual_observed_skips_without_labels() {
        let granted = paths(&[
            "a.archive",
            "b.missing",
            "c.notes",
            "d.archive",
            "e.omitted",
        ]);
        for local in [true, false] {
            let query = json!({"workspace":"w","maxEntries":1});
            let mut checked = vec![];
            let result = project(
                inner(&query),
                "w",
                &granted,
                DEFAULT_ENTRIES,
                local,
                |p| p != "e.omitted",
                |p, capture| {
                    checked.push(p.to_owned());
                    assert!(!capture);
                    match p {
                        "a.archive" => text_prefix(&mut &b"\0"[..], 1, false),
                        "b.missing" => Err(io::Error::other("ordinary unavailable")),
                        "c.notes" => text_prefix(&mut &b"x"[..], 1, false),
                        _ => panic!("unobserved or omitted label was read"),
                    }
                },
            )
            .unwrap();
            assert_eq!(checked, ["a.archive", "b.missing", "c.notes"]);
            let out = &result["structuredContent"];
            assert_eq!(out["coverage"], "explicitFileGrant");
            assert_eq!(out["unavailableFiles"], 1);
            assert_eq!(out["omittedGrantedPaths"], 1);
            if local {
                assert_eq!(
                    out["skipped"],
                    json!([{"path":"a.archive","reason":"binary-looking file"}])
                );
                assert!(out.get("skippedCount").is_none());
            } else {
                assert_eq!(out["skippedCount"], 1);
                assert!(out.get("skipped").is_none());
                assert!(!out.to_string().contains("a.archive"));
            }
        }
    }

    #[test]
    fn both_transports_reorder_complete_observations_after_known_binary_skips_only() {
        let grants = paths(&["a.dat", "p-a.txt", "p_a.txt", "z.txt"]);
        let prior = ["p-a.txt", "p_a.txt", "z.txt"];
        for (local, cap, blocked, unavailable, expected) in [
            (false, 4, false, false, vec!["p_a.txt", "p-a.txt", "z.txt"]),
            (true, 4, false, false, vec!["p_a.txt", "p-a.txt", "z.txt"]),
            (false, 3, false, false, prior.to_vec()),
            (true, 3, false, false, prior.to_vec()),
            (false, 1, false, false, vec!["p-a.txt"]),
            (true, 1, false, false, vec!["p-a.txt"]),
            (false, 4, true, false, prior[..2].to_vec()),
            (true, 4, true, false, prior[..2].to_vec()),
            (false, 4, false, true, prior[..2].to_vec()),
            (true, 4, false, true, prior[..2].to_vec()),
        ] {
            let mut checked = Vec::new();
            let value = project(
                inner(&json!({"workspace":"w","includeFiles":true,"maxEntries":cap})),
                "w",
                &grants,
                DEFAULT_ENTRIES,
                local,
                |path| !(blocked && path == "z.txt"),
                |path, capture| {
                    assert!(!capture);
                    checked.push(path.to_owned());
                    if unavailable && path == "z.txt" {
                        return Err(io::Error::other("gone"));
                    }
                    let bytes: &[u8] = if path == "a.dat" { b"\0" } else { b"x" };
                    text_prefix(&mut &bytes[..], 1, false)
                },
            )
            .unwrap();
            assert_eq!(
                checked,
                if cap == 1 {
                    vec!["a.dat", "p-a.txt"]
                } else if blocked {
                    vec!["a.dat", "p-a.txt", "p_a.txt"]
                } else {
                    vec!["a.dat", "p-a.txt", "p_a.txt", "z.txt"]
                }
            );
            let out = &value["structuredContent"];
            assert_eq!(out["files"], json!(expected));
            assert_eq!(out["unavailableFiles"], usize::from(unavailable));
            assert_eq!(out["omittedGrantedPaths"], usize::from(blocked));
            if !local {
                assert_eq!(out["skippedCount"], 1);
                assert!(out.get("skipped").is_none());
                assert!(!out.to_string().contains("a.dat"));
            } else {
                assert_eq!(
                    out["skipped"],
                    json!([{"path":"a.dat","reason":"binary-looking file"}])
                );
            }
        }
    }

    #[test]
    fn both_transports_sort_only_interior_ascii_spaces_in_complete_lists() {
        let old = [
            "folder one/a-a.txt",
            "folder one/a_a.txt",
            "folder_one/a.txt",
        ];
        for (local, cap, extra, expected) in [
            (false, 8, None, vec![old[1], old[0], old[2]]),
            (true, 8, None, vec![old[1], old[0], old[2]]),
            (false, 3, None, old.to_vec()),
            (true, 3, None, old.to_vec()),
            (true, 2, None, old[..2].to_vec()),
            (
                true,
                8,
                Some("z /old.txt"),
                vec![old[0], old[1], old[2], "z /old.txt"],
            ),
            (
                false,
                8,
                Some("z /old.txt"),
                vec![old[0], old[1], old[2], "z /old.txt"],
            ),
            (
                false,
                8,
                Some("zé.txt"),
                vec![old[0], old[1], old[2], "zé.txt"],
            ),
        ] {
            let mut grants = paths(&old);
            grants.extend(extra.map(str::to_owned));
            let mut checked = Vec::new();
            let out = project(
                inner(&json!({"workspace":"w","includeFiles":true,"maxEntries":cap})),
                "w",
                &grants,
                DEFAULT_ENTRIES,
                local,
                |_| true,
                |path, capture| {
                    assert!(!capture);
                    checked.push(path.to_owned());
                    text_prefix(&mut &b"x"[..], 1, false)
                },
            )
            .unwrap();
            let checked_expected: Vec<_> = old.iter().copied().chain(extra).take(cap).collect();
            assert_eq!(checked, checked_expected);
            assert_eq!(out["structuredContent"]["files"], json!(expected));
        }
    }

    #[test]
    fn complete_stdio_punctuation_order_does_not_change_candidates_or_http() {
        let raw = [
            "docs-ops/a.md",
            "docs_ops/a (draft).md",
            "docs_ops/a' notes.md",
            "docs_ops/a_1.md",
        ];
        let ordered = [
            "docs_ops/a (draft).md",
            "docs_ops/a_1.md",
            "docs_ops/a' notes.md",
            "docs-ops/a.md",
        ];
        let grants = paths(&raw);
        for (local, cap, actual, expected) in [
            (true, 8, &raw[..], &ordered[..]),
            (false, 8, &raw[..], &raw[..]),
            (true, 4, &raw[..], &raw[..]),
            (true, 1, &raw[..1], &raw[..1]),
        ] {
            let mut observed = Vec::new();
            let response = project(
                inner(&json!({"workspace":"w","includeFiles":true,"maxEntries":cap})),
                "w",
                &grants,
                DEFAULT_ENTRIES,
                local,
                |_| true,
                |p, capture| {
                    assert!(!capture);
                    observed.push(p.to_owned());
                    text_prefix(&mut &b"x"[..], 1, false)
                },
            )
            .unwrap();
            assert_eq!(observed, actual);
            assert_eq!(response["structuredContent"]["files"], json!(expected));
        }
    }

    #[test]
    fn connector_prefix_counts_exact_serialized_bytes() {
        let a = "a".repeat(1_000);
        let b = "b".repeat(1_000);
        let c = "c".repeat(1_000);
        let d = "d".repeat(992);
        let exact = "é".repeat(44);
        let one_more = format!("{exact}x");
        // Each of the first three consumes 1002 bytes excluding commas;
        // brackets + four commas + 994 bytes for d leave 90 for exact.
        assert_eq!(connector_file_list_len(&[&a, &b, &c, &d, &exact]), 5);
        assert_eq!(
            connector_file_list_len(&[&a, &b, &c, &d, &one_more, "z"]),
            4
        );
    }

    #[test]
    fn connector_does_not_resort_a_byte_truncated_portable_prefix() {
        // Punctuation reverses in the full stock display order. It must not
        // change the exposed membership of an already-bounded response.
        let width = "x".repeat(990);
        let names: Vec<_> = ["a-", "a_", "b-", "b_", "c-", "c_"]
            .iter()
            .map(|prefix| format!("{prefix}{width}.txt"))
            .collect();
        let granted = names.iter().cloned().collect();
        let mut checked = Vec::new();
        let value = project(
            inner(&json!({"workspace":"w","includeFiles":true})),
            "w",
            &granted,
            DEFAULT_ENTRIES,
            false,
            |_| true,
            |p, capture| {
                assert!(!capture);
                checked.push(p.to_owned());
                Ok(Probe {
                    text: true,
                    contents: None,
                })
            },
        )
        .unwrap();
        let out = &value["structuredContent"];
        assert_eq!(checked, names);
        assert_eq!(out["files"], json!(&names[..4]));
        assert_eq!(out["returnedFileCount"], 4);
        assert_eq!(out["omittedFiles"], 2);
        assert_eq!(out["truncated"], true);
    }

    #[test]
    fn connector_receipt_does_not_change_observation_or_local_result() {
        let long = "a".repeat(24);
        let names: Vec<_> = (0..64)
            .map(|index| format!("{index:02}/{}-{}.txt", long.repeat(3), "é".repeat(10)))
            .collect();
        let granted: BTreeSet<_> = names.iter().cloned().collect();
        let query = json!({"workspace":"w","includeFiles":true});
        let run = |args: &Value, local| {
            let mut checked = vec![];
            let value = project(
                inner(args),
                "w",
                &granted,
                DEFAULT_ENTRIES,
                local,
                |_| true,
                |path, capture| {
                    assert!(!capture);
                    checked.push(path.to_owned());
                    Ok(Probe {
                        text: true,
                        contents: None,
                    })
                },
            )
            .unwrap();
            (value["structuredContent"].clone(), checked)
        };
        let (local, checked_local) = run(&query, true);
        let (connector, checked_connector) = run(&query, false);
        assert_eq!(checked_local, checked_connector);
        assert_eq!(connector["checkedFiles"], names.len());
        assert_eq!(connector["fileCount"], names.len());
        assert_eq!(local["files"], json!(names));
        assert!(local.get("omittedFiles").is_none());
        assert_eq!(local["truncated"], false);
        let transmitted = connector["files"].as_array().unwrap();
        assert!(transmitted.len() < names.len());
        assert_eq!(connector["returnedFileCount"], transmitted.len());
        assert_eq!(connector["omittedFiles"], names.len() - transmitted.len());
        assert_eq!(connector["truncated"], true);
        assert!(connector["next"].as_str().unwrap().contains("relai_read"));
        let (without_list, checked) = run(&json!({"workspace":"w"}), false);
        assert_eq!(checked, checked_connector);
        assert!(without_list.get("files").is_none());
        assert!(without_list.get("returnedFileCount").is_none());
        assert_eq!(without_list["omittedFiles"], 0);
        assert_eq!(without_list["truncated"], false);
    }

    #[test]
    fn connector_omits_empty_manifest_and_hint_arrays_only() {
        let empty = json!([]);
        for (path, names) in [("note.txt", None), ("Makefile", Some(json!(["Makefile"])))] {
            for local in [false, true] {
                let query = json!({"workspace":"w","includeFiles":false});
                let result = project(
                    inner(&query),
                    "w",
                    &paths(&[path]),
                    DEFAULT_ENTRIES,
                    local,
                    |_| true,
                    |p, capture| {
                        assert_eq!(p, path);
                        assert!(!capture);
                        text_prefix(&mut &b"hello"[..], 5, false)
                    },
                )
                .unwrap();
                let value = &result["structuredContent"];
                assert_eq!(
                    value.get("manifests"),
                    names.as_ref().or_else(|| local.then_some(&empty))
                );
                assert_eq!(value.get("hints"), local.then_some(&empty));
                assert!(!value.as_object().unwrap().contains_key("manifestContents"));
            }
        }
    }

    #[test]
    fn native_receipt_cap_matches_real_json_including_escapes() {
        let wire = json!({"text": "\u{0}\"\\\n🐱", "tree": [{"path": "水"}, null]});
        let size = serde_json::to_vec(&wire).unwrap().len();
        for cap in 0..=size + 2 {
            assert_eq!(receipt_fits(&wire, cap), size <= cap);
        }
        let oversized = json!({"manifestContents": {"go.mod": "\u{1f}".repeat(MAX_RECEIPT_BYTES)}});
        assert!(!receipt_fits(&oversized, MAX_RECEIPT_BYTES));
        // A NUL is not conclusive if the promised descriptor probe later
        // fails: preserve the unavailable outcome instead of reporting binary.
        assert!(text_prefix(&mut &b"\0short"[..], 8000, true).is_err());
    }

    #[test]
    fn validate_before_callback_and_sniff_no_more_than_release_limit() {
        for args in [
            json!({"workspace":"other"}),
            json!({"workspace":"w","root":"/tmp"}),
            json!({"workspace":"w","maxEntries":0}),
            json!({"workspace":"w","includeFiles":1}),
        ] {
            assert!(
                project(
                    inner(&args),
                    "w",
                    &paths(&["a.txt"]),
                    DEFAULT_ENTRIES,
                    false,
                    |_| unreachable!(),
                    |_, _| unreachable!()
                )
                .is_err()
            );
        }
        let mut body = vec![b'a'; PROBE_BYTES];
        body.push(0);
        assert!(
            text_prefix(&mut body.as_slice(), body.len() as u64, false)
                .unwrap()
                .text
        );
        body[PROBE_BYTES - 1] = 0;
        assert!(
            !text_prefix(&mut body.as_slice(), body.len() as u64, false)
                .unwrap()
                .text
        );
        assert!(text_prefix(&mut &b""[..], 1, false).is_err());
    }
}
