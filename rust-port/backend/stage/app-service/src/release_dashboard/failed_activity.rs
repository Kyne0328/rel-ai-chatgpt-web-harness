//! Mock-only retained Troubleshooting activity for an explicitly sealed
//! disposable fixture. The normal service does not register this module.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashSet, VecDeque},
    ffi::{CStr, CString},
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::Path,
};

const MAX_FILE: usize = 256 * 1024;
const MAX_LINE: usize = 16 * 1024;
const MAX_RECORDS: usize = 4096;
const INPUT_WINDOW: usize = 200;
const OUTPUT_WINDOW: usize = 20;
const PRIMARY: &CStr = c"audit.jsonl";
const ROTATED: &CStr = c"audit.jsonl.1";

#[derive(Clone, Copy)]
pub(super) enum FixtureScope {
    All,
    ProjectA,
    ProjectB,
    EmptyProject,
}

impl FixtureScope {
    fn workspace(self) -> Option<&'static str> {
        match self {
            Self::All => None,
            Self::ProjectA => Some("project-a"),
            Self::ProjectB => Some("project-b"),
            Self::EmptyProject => Some("project-empty"),
        }
    }
}

pub(super) struct FixtureReceipt {
    pub(super) primary_sha256: [u8; 32],
    pub(super) rotated_sha256: Option<[u8; 32]>,
}

pub(super) struct FixtureCapture<'a> {
    pub(super) test_scratch: &'a Path,
    pub(super) capture_name: &'a str,
    pub(super) receipt: FixtureReceipt,
}

/// None is deliberately disabled. Disabled, unsound and unreadable are
/// indistinguishable from outside; an explicitly captured empty window is
/// not reported when no evidence could be checked.
pub(super) fn read_fixture(input: Option<FixtureCapture<'_>>, scope: FixtureScope) -> Value {
    let Some(entries) = input.and_then(|input| read_sealed(input, scope)) else {
        return json!({"available":false,"count":null,"entries":[]});
    };
    json!({"available":true,"count":entries.len(),"entries":entries})
}

fn read_sealed(input: FixtureCapture<'_>, scope: FixtureScope) -> Option<Vec<Value>> {
    let scratch_path = input.test_scratch;
    let scratch_name = scratch_path.file_name()?.to_str()?;
    if !safe_leaf(scratch_name, ".relai-failed-audit-test-")
        || !safe_leaf(input.capture_name, "relai-release-failed-audit-")
        || !scratch_path.is_absolute()
        || scratch_path.canonicalize().ok()? != scratch_path
    {
        return None;
    }
    let uid = unsafe { libc::geteuid() }; // SAFETY: geteuid has no pointer arguments.
    let original = fs::symlink_metadata(scratch_path).ok()?;
    if !owned_directory(&original, uid) {
        return None;
    }
    let scratch = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(scratch_path)
        .ok()?;
    if !same_directory(&original, &scratch.metadata().ok()?, uid) {
        return None;
    }
    let leaf = CString::new(input.capture_name).ok()?;
    let seed = open_at(&scratch, &leaf, libc::O_DIRECTORY).ok()?;
    let initial = seed.metadata().ok()?;
    if !owned_directory(&initial, uid) {
        return None;
    }

    // The producer supplies expected bytes independently of these opens.
    // Every nonempty read is checked against both SHA and stable identity.
    let primary = read_slot(&seed, PRIMARY, Some(input.receipt.primary_sha256), uid)??;
    let rotated = read_slot(&seed, ROTATED, input.receipt.rotated_sha256, uid)?;
    let entries = project(
        &primary.bytes,
        rotated.as_ref().map(|capture| capture.bytes.as_slice()),
        scope,
    )?;
    if !slot_unchanged(&seed, PRIMARY, Some(&primary.stamp), uid)
        || !slot_unchanged(&seed, ROTATED, rotated.as_ref().map(|r| &r.stamp), uid)
        || !same_directory(
            &initial,
            &open_at(&scratch, &leaf, libc::O_DIRECTORY)
                .ok()?
                .metadata()
                .ok()?,
            uid,
        )
        || !same_directory(&original, &fs::symlink_metadata(scratch_path).ok()?, uid)
    {
        return None;
    }
    Some(entries)
}

fn safe_leaf(value: &str, prefix: &str) -> bool {
    value.strip_prefix(prefix).is_some_and(|suffix| {
        !suffix.is_empty()
            && suffix.len() <= 32
            && suffix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    })
}

fn owned_directory(meta: &Metadata, uid: u32) -> bool {
    meta.is_dir() && meta.uid() == uid && meta.mode() & 0o7777 == 0o700
}

fn same_directory(before: &Metadata, after: &Metadata, uid: u32) -> bool {
    owned_directory(after, uid) && before.dev() == after.dev() && before.ino() == after.ino()
}

fn open_at(parent: &File, name: &CStr, additional_flags: libc::c_int) -> io::Result<File> {
    // SAFETY: parent owns a live descriptor, name is a NUL-terminated
    // leaf, no write/create flags are set, and a successful fd is owned here.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY
                | libc::O_NOFOLLOW
                | libc::O_NONBLOCK
                | libc::O_CLOEXEC
                | additional_flags,
        )
    };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        // SAFETY: a successful openat transferred this descriptor.
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

#[derive(PartialEq, Eq)]
struct Stamp {
    identity: (u64, u64, u64),
    modified: (i64, i64, i64, i64),
}

fn file_stamp(meta: &Metadata, uid: u32) -> Option<Stamp> {
    (meta.is_file()
        && meta.uid() == uid
        && meta.nlink() == 1
        && meta.mode() & 0o7777 == 0o600
        && meta.len() <= MAX_FILE as u64)
        .then(|| Stamp {
            identity: (meta.dev(), meta.ino(), meta.len()),
            modified: (
                meta.mtime(),
                meta.mtime_nsec(),
                meta.ctime(),
                meta.ctime_nsec(),
            ),
        })
}

struct Slot {
    bytes: Vec<u8>,
    stamp: Stamp,
}

fn read_slot(
    dir: &File,
    name: &CStr,
    expected: Option<[u8; 32]>,
    uid: u32,
) -> Option<Option<Slot>> {
    match (open_at(dir, name, 0), expected) {
        (Err(error), None) if error.kind() == io::ErrorKind::NotFound => Some(None),
        (Ok(mut file), Some(expected)) => {
            let stamp = file_stamp(&file.metadata().ok()?, uid)?;
            let mut bytes = Vec::with_capacity(stamp.identity.2 as usize);
            (&mut file)
                .take((MAX_FILE + 1) as u64)
                .read_to_end(&mut bytes)
                .ok()?;
            if bytes.len() as u64 != stamp.identity.2
                || file_stamp(&file.metadata().ok()?, uid)? != stamp
                || <[u8; 32]>::from(Sha256::digest(&bytes)) != expected
            {
                return None;
            }
            Some(Some(Slot { bytes, stamp }))
        }
        _ => None,
    }
}

fn slot_unchanged(dir: &File, name: &CStr, expected: Option<&Stamp>, uid: u32) -> bool {
    match (open_at(dir, name, 0), expected) {
        (Err(error), None) => error.kind() == io::ErrorKind::NotFound,
        (Ok(file), Some(stamp)) => {
            file.metadata()
                .ok()
                .and_then(|meta| file_stamp(&meta, uid))
                .as_ref()
                == Some(stamp)
        }
        _ => false,
    }
}

struct Failure {
    ts: Option<String>,
    sort_source: String,
    tool: &'static str,
    code: &'static str,
    summary: &'static str,
}

fn project(primary: &[u8], rotated: Option<&[u8]>, scope: FixtureScope) -> Option<Vec<Value>> {
    let alias = scope.workspace();
    let sources = [rotated.filter(|_| alias.is_some()), Some(primary)];
    let mut seen = HashSet::new();
    let mut recent = VecDeque::with_capacity(INPUT_WINDOW);
    for source in sources.into_iter().flatten() {
        let content = std::str::from_utf8(source).ok()?;
        // The release writer appends whole LF-terminated records. A partial
        // last record or malformed row is not a verified empty/safe window.
        if !content.is_empty() && !content.ends_with('\n') {
            return None;
        }
        for (i, line) in content.lines().enumerate() {
            if i >= MAX_RECORDS || line.len() > MAX_LINE {
                return None;
            }
            if line.trim().is_empty() {
                continue;
            }
            let row = serde_json::from_str::<Value>(line).ok()?;
            if !row.is_object() {
                return None;
            }
            // Release audit dedup occurs before scope and before its window.
            // This temporary key is never serialized or used as an output ID.
            let id = row["auditId"].as_str().unwrap_or("");
            if id.len() > 128 {
                return None;
            }
            if !id.is_empty() && !seen.insert(id.to_owned()) {
                continue;
            }
            if alias.is_some_and(|expected| row["workspace"].as_str() != Some(expected)) {
                continue;
            }
            if recent.len() == INPUT_WINDOW {
                recent.pop_front();
            }
            recent.push_back(failure(&row));
        }
    }

    let mut failures: Vec<_> = recent.into_iter().flatten().collect();
    failures.sort_by(|a, b| {
        a.ts.cmp(&b.ts)
            .then_with(|| compare_sources(a.sort_source.as_bytes(), b.sort_source.as_bytes()))
    });
    let start = failures.len().saturating_sub(OUTPUT_WINDOW);
    Some(
        failures
            .into_iter()
            .skip(start)
            .map(|failure| {
                json!({
                    "ts":failure.ts,
                    "tool":failure.tool,
                    "errorCode":failure.code,
                    "error":failure.summary,
                    "result":"failed",
                })
            })
            .collect(),
    )
}

fn failure(row: &Value) -> Option<Failure> {
    if row["ok"] != false && !truthy(&row["error"]) {
        return None;
    }
    let tool_name = label(&row["tool"])
        .or_else(|| label(&row["type"]))
        .unwrap_or("activity");
    let sorting = label(&row["source"])
        .or_else(|| label(&row["tool"]))
        .or_else(|| label(&row["type"]));
    let sort_source = sorting
        .filter(|v| {
            v.len() <= 80
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        })
        .unwrap_or("")
        .to_ascii_lowercase();
    let ts = [
        label(&row["ts"]),
        label(&row["at"]),
        label(&row["createdAt"]),
    ]
    .into_iter()
    .flatten()
    .next()
    .filter(|s| valid_utc(s))
    .map(str::to_owned);
    let (code, summary) = match label(&row["errorCode"]).unwrap_or("") {
        "INVALID_TOOL_ARGUMENTS" => ("INVALID_TOOL_ARGUMENTS", "Invalid tool arguments."),
        "WORKSPACE_NOT_CONFIGURED" => {
            ("WORKSPACE_NOT_CONFIGURED", "The project is not configured.")
        }
        "WORKSPACE_PATH_UNAVAILABLE" => (
            "WORKSPACE_PATH_UNAVAILABLE",
            "The configured project is unavailable.",
        ),
        "WORKSPACE_PATH_NOT_CONFIGURED" => (
            "WORKSPACE_PATH_NOT_CONFIGURED",
            "The requested project is not configured.",
        ),
        "WORKSPACE_ALIAS_INVALID" => (
            "WORKSPACE_ALIAS_INVALID",
            "The project selection was invalid.",
        ),
        "PERMISSION_DENIED" => ("PERMISSION_DENIED", "Access was denied."),
        "FILE_NOT_FOUND" => ("FILE_NOT_FOUND", "The requested file was unavailable."),
        "TASK_NOT_FOUND" => ("TASK_NOT_FOUND", "The selected task was unavailable."),
        "CANCELLED" => ("CANCELLED", "The operation was cancelled."),
        "TIMEOUT" => ("TIMEOUT", "The operation timed out."),
        "TOOL_EXECUTION_FAILED" => ("TOOL_EXECUTION_FAILED", "The tool could not complete."),
        _ => ("", "Failed activity"),
    };
    Some(Failure {
        ts,
        sort_source,
        tool: allowlisted_tool(tool_name),
        code,
        summary,
    })
}

fn label(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| !s.is_empty())
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(v) => v.as_f64().is_some_and(|n| n != 0.0),
        Value::String(v) => !v.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

fn allowlisted_tool(tool: &str) -> &'static str {
    const TOOLS: &[&str] = &[
        "read",
        "relai_read",
        "snapshot",
        "relai_snapshot",
        "search.text",
        "search.semantic",
        "relai_search",
        "inspect",
        "relai_inspect",
        "work.status",
        "work.history",
        "relai_work",
        "exec",
        "relai_exec",
        "validate.checks",
        "relai_validate",
    ];
    TOOLS
        .iter()
        .copied()
        .find(|known| *known == tool)
        .unwrap_or("activity")
}

fn valid_utc(value: &str) -> bool {
    let b = value.as_bytes();
    if b.len() != 24
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || b[19] != b'.'
        || b[23] != b'Z'
    {
        return false;
    }
    let n = |start: usize, end: usize| -> Option<u16> {
        b[start..end].iter().try_fold(0_u16, |v, &d| {
            d.is_ascii_digit().then(|| v * 10 + (d - b'0') as u16)
        })
    };
    let (Some(year), Some(month), Some(day), Some(hour), Some(minute), Some(second), Some(_)) = (
        n(0, 4),
        n(5, 7),
        n(8, 10),
        n(11, 13),
        n(14, 16),
        n(17, 19),
        n(20, 23),
    ) else {
        return false;
    };
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(400) || (year.is_multiple_of(4) && !year.is_multiple_of(100)) => {
            29
        }
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&day) && hour < 24 && minute < 60 && second < 60
}

fn compare_sources(mut a: &[u8], mut b: &[u8]) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    while let (Some(&x), Some(&y)) = (a.first(), b.first()) {
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let m = a.iter().take_while(|d| d.is_ascii_digit()).count();
            let n = b.iter().take_while(|d| d.is_ascii_digit()).count();
            let lhs = &a[a[..m].iter().take_while(|&&d| d == b'0').count()..m];
            let rhs = &b[b[..n].iter().take_while(|&&d| d == b'0').count()..n];
            let order = lhs.len().cmp(&rhs.len()).then_with(|| lhs.cmp(rhs));
            if order != Ordering::Equal {
                return order;
            }
            a = &a[m..];
            b = &b[n..];
        } else {
            let weight = |d| match d {
                b'_' => 1,
                b'-' => 2,
                b'.' => 3,
                _ => d,
            };
            let order = weight(x).cmp(&weight(y));
            if order != Ordering::Equal {
                return order;
            }
            a = &a[1..];
            b = &b[1..];
        }
    }
    a.len().cmp(&b.len())
}
