//! Rel.AI 1.3.0 relai_snapshot granted-file inventory and bounded manifest observation.
//! A file grant cannot establish repository-wide counts, policy or Git facts.
//! Authorization, descriptor I/O and the grant itself stay outside this module.
use serde_json::{Map, Value, json};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    io::{self, Read},
};

pub(crate) const NAME: &str = "relai_snapshot";
pub(crate) const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const PROBE_BYTES: usize = 8_000;
const DEFAULT_ENTRIES: f64 = 3_000.0;
const MAX_ENTRIES: f64 = 20_000.0;
const MAX_GRANTED_FILES: usize = 100;
const MAX_PATH_BYTES: usize = 1_000;
const MAX_RECEIPT_BYTES: usize = 224 * 1024;
const REFUSED: &str = "Snapshot denied or workspace unavailable.";
const MANIFESTS: &[&str] = &[
    "package.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "package-lock.json",
    "pyproject.toml",
    "requirements.txt",
    "Cargo.toml",
    "go.mod",
    "pubspec.yaml",
    "Makefile",
];

fn content_label(path: &str) -> bool {
    // Literal recognized root leaves only, not package-manager configuration,
    // scripts, lockfiles, or a broadened hierarchy search.
    matches!(path, "Cargo.toml" | "go.mod")
}

pub(crate) fn manifest_contents_available(paths: &BTreeSet<String>) -> bool {
    paths.iter().any(|path| content_label(path))
}

pub(crate) fn tool(manifest_contents: bool) -> Value {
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

pub(crate) struct Probe {
    text: bool,
    contents: Option<String>,
}

/// Use exactly the old probe budget. The already-read prefix becomes content
/// only when it contains the whole selected ordinary text manifest. The
/// caller still rejects link, descriptor or metadata instability.
pub(crate) fn text_prefix(reader: &mut dyn Read, len: u64, capture: bool) -> io::Result<Probe> {
    let lower = len.min(PROBE_BYTES as u64) as usize;
    let mut probe = [0; PROBE_BYTES];
    reader.read_exact(&mut probe[..lower])?;
    let bytes = &probe[..lower];
    let text = !bytes.contains(&0);
    let contents = if capture && text && len == lower as u64 {
        std::str::from_utf8(bytes)
            .ok()
            .filter(|contents| ordinary_manifest_text(contents))
            .map(str::to_owned)
    } else {
        None
    };
    Ok(Probe { text, contents })
}

fn ordinary_manifest_text(text: &str) -> bool {
    !text.char_indices().any(|(offset, ch)| {
        (ch.is_control()
            && !matches!(ch, '\n' | '\t')
            && !(ch == '\r' && text.as_bytes().get(offset + 1) == Some(&b'\n')))
            || matches!(
                ch,
                '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
            )
    })
}

fn display_cmp(left: &str, right: &str) -> Ordering {
    fn key_order(l: &str, r: &str) -> Ordering {
        l.bytes()
            .map(|b| b.to_ascii_lowercase())
            .cmp(r.bytes().map(|b| b.to_ascii_lowercase()))
            .then_with(|| r.cmp(l))
    }
    let mut l = left.split('/');
    let mut r = right.split('/');
    loop {
        match (l.next(), r.next()) {
            (Some(a), Some(b)) => {
                let ord = key_order(a, b);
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

pub(crate) fn call(
    args: &Map<String, Value>,
    alias: &str,
    paths: &BTreeSet<String>,
    local_manifest_contents: bool,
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
        .unwrap_or(Some(DEFAULT_ENTRIES))
        .filter(|v| (1.0..=MAX_ENTRIES).contains(v))
        .ok_or(REFUSED)?;
    let limit = effective.ceil() as usize;
    let allowed = |path: &str| path.len() <= MAX_PATH_BYTES && eligible(path);
    let mut candidates: Vec<_> = paths
        .iter()
        .map(String::as_str)
        .filter(|p| allowed(p))
        .collect();
    candidates.sort_unstable_by(|left, right| display_cmp(left, right));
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
        let capture = local_manifest_contents && include_files && content_label(path);
        match observe_once(path, capture) {
            Some(true) => files.push(path),
            Some(false) => skipped.push(json!({"path":path,"reason":"binary-looking file"})),
            None => unavailable += 1,
        }
    }
    // Release reports manifest names independent of visible tree budget.
    // Only an exact already-granted, successfully observed candidate qualifies.
    let manifests: Vec<_> = MANIFESTS
        .iter()
        .copied()
        .filter(|p| paths.contains(*p) && allowed(p) && observe_once(p, false) == Some(true))
        .collect();
    let hints: Vec<_> = [
        (&["package.json"][..], "Node/JavaScript/TypeScript project"),
        (&["pyproject.toml", "requirements.txt"], "Python project"),
        (&["Cargo.toml"], "Rust project"),
        (&["go.mod"], "Go project"),
        (&["pubspec.yaml"], "Flutter/Dart project"),
    ]
    .into_iter()
    .filter_map(|(names, hint)| names.iter().any(|n| manifests.contains(n)).then_some(hint))
    .collect();

    // Coverage qualifies all counts, whether or not includeFiles is set.
    // Do not output empty placeholders for unobserved global release facts.
    let count = files.len();
    let manifest_checked_outside_list = observed.len() - checked_count;
    let mut out = json!({
        "ok":true,"workspace":alias,"coverage":"explicitFileGrant",
        "fileCount":count,"effectiveMaxEntries":effective,"truncated":count==limit,
        "grantedFiles":paths.len(),"checkedFiles":checked_count,
        "additionalManifestsChecked":manifest_checked_outside_list,
        "unavailableFiles":unavailable,"omittedGrantedPaths":protected_count,
        "skipped":skipped,"manifests":manifests,"hints":hints,
        "notInspected":["workspaceTree","workspaceCollectionPolicy","workspaceSources",
            "git","commandDiscovery","manifestContents","instructions","skills","operationJournal"]
    });
    if include_files {
        out["files"] = json!(files);
    }
    let wire = |payload| {
        json!({
            "content":[{"type":"text","text":format!("Found {count} readable candidates in the explicit file grant. This is not a full workspace inventory.")}],
            "structuredContent":payload,"isError":false
        })
    };
    let fits =
        |v: &Value| serde_json::to_vec(v).is_ok_and(|bytes| bytes.len() <= MAX_RECEIPT_BYTES);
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
            return Ok(expanded);
        }
    }
    let wire = wire(out);
    if !fits(&wire) {
        return Err(REFUSED);
    }
    Ok(wire)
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
    fn limits_tree_without_widening_manifest_observations() {
        let granted = paths(&[
            "Cargo.toml",
            "docs/a.txt",
            "package.json",
            "readme.md",
            ".env.hidden",
        ]);
        let mut checked = Vec::new();
        let value = call(
            inner(&json!({"workspace":"w","includeFiles":true,"maxEntries":1})),
            "w",
            &granted,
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
    fn numeric_fraction_and_unavailable_are_not_claimed_as_files() {
        let granted = paths(&["a.dat", "b.py", "c.rs", "z.txt"]);
        let value = call(
            inner(&json!({"workspace":"w","includeFiles":true,"maxEntries":1.5})),
            "w",
            &granted,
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
        assert_eq!(value["skipped"][0]["path"], "a.dat");
        assert!(!value.to_string().contains("private detail"));
        assert!(!value.to_string().contains("b.py"));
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
                call(
                    inner(&args),
                    "w",
                    &paths(&["a.txt"]),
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
