//! Isolated adapter for an independently approved, closed synthetic fixture.
//! The normal service does not register this module. The caller owns launch
//! approval and Dashboard authentication; this only enriches a trusted report.
use super::failed_activity::{FixtureCapture, FixtureReceipt, FixtureScope, read_fixture};
use serde_json::{Value, json};
use std::{
    ffi::{CStr, CString},
    fmt::Write as _,
    fs::{self, File, Metadata, OpenOptions},
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::Mutex,
};

const PRIMARY: &CStr = c"audit.jsonl";
const ROTATION: &CStr = c"audit.jsonl.1";
const MAX_FILE_BYTES: u64 = 256 * 1024;
const MAX_ROWS: usize = 20;
const MAX_ROW_BYTES: usize = 171;

pub(super) struct LaunchReceipt<'a> {
    pub(super) test_scratch: &'a Path,
    pub(super) captured_leaf: &'a str,
    pub(super) workspace: &'a str,
    pub(super) primary_sha256: &'a str,
    pub(super) rotated_sha256_or_absent: &'a str,
}

pub(super) struct FailedActivityAttachment {
    scratch: PathBuf,
    leaf: CString,
    workspace: &'static str,
    scope: FixtureScope,
    primary: [u8; 32],
    rotated: Option<[u8; 32]>,
    // Lock and retire on first contradiction. A later copy with matching
    // bytes is not a new authorization and cannot bring this latch back.
    seal: Mutex<Option<CaptureSeal>>,
}

#[derive(PartialEq, Eq)]
struct CaptureSeal {
    scratch: (u64, u64),
    capture: FileStamp,
    primary: FileStamp,
    rotation: Option<FileStamp>,
}

#[derive(PartialEq, Eq)]
struct FileStamp {
    stamp: (u64, u64, u64, u32),
    clock: (i64, i64, i64, i64),
}

impl FailedActivityAttachment {
    /// Receive only the explicitly approved launcher operands, never an
    /// HTTP request, environment fallback, or a source picked by Settings.
    /// This observes only fixed descriptor metadata; it reads no file body.
    pub(super) fn from_owner_launch(
        config: &Value,
        input: LaunchReceipt<'_>,
    ) -> Result<Self, &'static str> {
        const INVALID: &str = "Invalid closed failed-activity fixture selection.";
        let (workspace, scope) = match input.workspace {
            "project-a" => ("project-a", FixtureScope::ProjectA),
            "project-b" => ("project-b", FixtureScope::ProjectB),
            "project-empty" => ("project-empty", FixtureScope::EmptyProject),
            _ => return Err(INVALID),
        };
        let trusted_workspace = config
            .get("workspaces")
            .and_then(Value::as_object)
            .and_then(|workspaces| workspaces.get(workspace))
            .and_then(|entry| entry.get("path"))
            .and_then(Value::as_str)
            .is_some_and(|path| Path::new(path).is_absolute());
        if !trusted_workspace
            || !input.test_scratch.is_absolute()
            || !input
                .test_scratch
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| valid_leaf(name, ".relai-failed-audit-test-"))
            || !valid_leaf(input.captured_leaf, "relai-release-failed-audit-")
        {
            return Err(INVALID);
        }
        let leaf = CString::new(input.captured_leaf).map_err(|_| INVALID)?;
        let primary = digest(input.primary_sha256).ok_or(INVALID)?;
        let rotated = if input.rotated_sha256_or_absent == "absent" {
            None
        } else {
            Some(digest(input.rotated_sha256_or_absent).ok_or(INVALID)?)
        };
        let seal = capture_seal(input.test_scratch, &leaf, rotated.is_some());
        Ok(Self {
            scratch: input.test_scratch.to_owned(),
            leaf,
            workspace,
            scope,
            primary,
            rotated,
            seal: Mutex::new(seal),
        })
    }

    /// Takes the real Diagnostics response *after* its route has authorized
    /// the cookie and resolved the configured workspace. The unselected
    /// route and all existing failures remain unchanged, without any probe.
    pub(super) fn enrich(&self, (status, base): (u16, Value)) -> (u16, Value) {
        if status != 200 || base["ok"] != true || base["scope"]["workspace"] != self.workspace {
            return (status, base);
        }
        if !base_compatible(&base) {
            return unavailable();
        }
        let Ok(mut seal) = self.seal.lock() else {
            return unavailable();
        };
        let Some(initial) = seal.as_ref() else {
            return unavailable();
        };
        let Some(evidence) = self
            .read_same(initial)
            .filter(|rows| released_rows_are_bounded(rows))
        else {
            *seal = None;
            return unavailable();
        };
        match enrich_report(base, evidence) {
            Some(report) => (200, report),
            None => unavailable(),
        }
    }

    fn read_same(&self, initial: &CaptureSeal) -> Option<Vec<Value>> {
        if capture_seal(&self.scratch, &self.leaf, self.rotated.is_some()).as_ref() != Some(initial)
        {
            return None;
        }

        let evidence = read_fixture(
            Some(FixtureCapture {
                test_scratch: &self.scratch,
                capture_name: self.leaf.to_str().ok()?,
                receipt: FixtureReceipt {
                    primary_sha256: self.primary,
                    rotated_sha256: self.rotated,
                },
            }),
            self.scope,
        );
        if capture_seal(&self.scratch, &self.leaf, self.rotated.is_some()).as_ref() != Some(initial)
            || evidence["available"] != true
        {
            return None;
        }
        let count = evidence["count"].as_u64()?;
        let entries = evidence.get("entries")?.as_array()?;
        if count != entries.len() as u64 {
            return None;
        }
        Some(entries.clone())
    }
}

fn digest(value: &str) -> Option<[u8; 32]> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    let mut out = [0; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn valid_leaf(value: &str, prefix: &str) -> bool {
    value.strip_prefix(prefix).is_some_and(|suffix| {
        !suffix.is_empty()
            && suffix.len() <= 32
            && suffix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    })
}

fn capture_seal(scratch_path: &Path, leaf: &CStr, has_rotation: bool) -> Option<CaptureSeal> {
    if scratch_path.canonicalize().ok()? != scratch_path {
        return None;
    }
    // SAFETY: geteuid has no arguments or memory preconditions.
    let uid = unsafe { libc::geteuid() };
    let initial = fs::symlink_metadata(scratch_path).ok()?;
    if !owned_dir(&initial, uid) {
        return None;
    }
    let scratch = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(scratch_path)
        .ok()?;
    let scratch_meta = scratch.metadata().ok()?;
    if !same_dir(&initial, &scratch_meta, uid) {
        return None;
    }
    let capture = metadata_open(&scratch, leaf).ok()?;
    let capture_meta = capture.metadata().ok()?;
    if !owned_dir(&capture_meta, uid) {
        return None;
    }

    let primary = slot(&capture, PRIMARY, true, uid)??;
    let rotation = slot(&capture, ROTATION, has_rotation, uid)?;
    let capture_stamp = stamp(&capture_meta);
    if slot(&capture, PRIMARY, true, uid)?.as_ref() != Some(&primary)
        || slot(&capture, ROTATION, has_rotation, uid)? != rotation
        || stamp(&metadata_open(&scratch, leaf).ok()?.metadata().ok()?) != capture_stamp
        || !same_dir(&initial, &fs::symlink_metadata(scratch_path).ok()?, uid)
    {
        return None;
    }

    Some(CaptureSeal {
        scratch: (scratch_meta.dev(), scratch_meta.ino()),
        capture: capture_stamp,
        primary,
        rotation,
    })
}

fn owned_dir(meta: &Metadata, uid: u32) -> bool {
    meta.is_dir() && meta.uid() == uid && meta.mode() & 0o7777 == 0o700
}

fn same_dir(a: &Metadata, b: &Metadata, uid: u32) -> bool {
    owned_dir(b, uid) && a.dev() == b.dev() && a.ino() == b.ino()
}

fn stamp(meta: &Metadata) -> FileStamp {
    FileStamp {
        stamp: (meta.dev(), meta.ino(), meta.len(), meta.mode()),
        clock: (
            meta.mtime(),
            meta.mtime_nsec(),
            meta.ctime(),
            meta.ctime_nsec(),
        ),
    }
}

fn slot(dir: &File, name: &CStr, present: bool, uid: u32) -> Option<Option<FileStamp>> {
    match metadata_open(dir, name) {
        Err(error) if !present && error.kind() == io::ErrorKind::NotFound => Some(None),
        Ok(file) if present => {
            let meta = file.metadata().ok()?;
            (meta.is_file()
                && meta.uid() == uid
                && meta.mode() & 0o7777 == 0o600
                && meta.nlink() == 1
                && meta.len() <= MAX_FILE_BYTES)
                .then(|| Some(stamp(&meta)))
        }
        _ => None,
    }
}

fn metadata_open(dir: &File, name: &CStr) -> io::Result<File> {
    // SAFETY: dir is live, name is a NUL-terminated fixed leaf and
    // O_PATH owns only a metadata descriptor. It does not open a body,
    // follow a symlink, start a device or block on a FIFO.
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        // SAFETY: a successful openat transferred this descriptor.
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

fn released_rows_are_bounded(rows: &[Value]) -> bool {
    rows.len() <= MAX_ROWS
        && rows.iter().all(|row| {
            row.as_object().is_some_and(|fields| fields.len() == 5)
                && row["result"] == "failed"
                && row["tool"].is_string()
                && row["errorCode"].is_string()
                && row["error"].is_string()
                && row.get("ts").is_some_and(|date| {
                    date.is_null() || date.as_str().is_some_and(|s| s.len() == 24)
                })
                && row.to_string().len() <= MAX_ROW_BYTES
        })
}

fn base_compatible(base: &Value) -> bool {
    base["generatedAt"].is_string()
        && base["logs"]["failedActivity"]
            .as_array()
            .is_some_and(Vec::is_empty)
        && base["findings"].as_array().is_some_and(|findings| {
            findings.len() <= 12
                && findings
                    .iter()
                    .filter(|item| item["id"] == "diagnostics_unavailable::")
                    .count()
                    == 1
        })
}

fn enrich_report(mut base: Value, rows: Vec<Value>) -> Option<Value> {
    let findings = base["findings"].as_array_mut()?;
    let runtime = findings
        .iter_mut()
        .find(|finding| finding["id"] == "diagnostics_unavailable::")?;
    runtime["title"] = "Live runtime and activity diagnostics were not checked".into();
    runtime["impact"] =
        "Service logs, live failed activity, and host resources were not collected by this report."
            .into();
    findings.push(json!({
        "id":"closed_failed_activity_capture::",
        "severity":"info",
        "code":"closed_failed_activity_capture",
        "title":"Approved closed capture only",
        "impact":"Only the latest retained failures in this independently approved closed sample are shown. These are not live activity or complete failure history.",
        "recommendation":"Use these categories for this selected sample only.",
        "action":{"label":"Review troubleshooting","href":"#diagnostics"},
        "context":[],
        "details":{"scopeLimited":true,"source":"closed_fixture"},
    }));
    let counts =
        findings.iter().try_fold(
            (0, 0, 0),
            |(error, warning, info), item| match item["severity"].as_str()? {
                "error" => Some((error + 1, warning, info)),
                "warning" => Some((error, warning + 1, info)),
                "info" => Some((error, warning, info + 1)),
                _ => None,
            },
        )?;
    base["summary"] = json!({
        "blocking":counts.0,"warnings":counts.1,"recommendations":counts.2,
        "total":findings.len(),
    });
    base["logs"]["failedActivity"] = rows.into();
    base["reportText"] = copy_text(&base, counts)?.into();
    Some(base)
}

fn copy_text(base: &Value, (blocking, warnings, info): (usize, usize, usize)) -> Option<String> {
    let generated = base["generatedAt"].as_str()?;
    let alias = base["scope"]["workspace"].as_str()?;
    let mut text = format!(
        "Rel.AI MCP diagnostic report\nGenerated: {generated}\nScope: {alias}\nFindings: {blocking} blocking, {warnings} warnings, {info} recommendations"
    );
    for finding in base["findings"].as_array()? {
        write!(
            text,
            "\n\n[{}] {}\n{}\nImpact: {}\nAction: {}",
            finding["severity"].as_str()?.to_ascii_uppercase(),
            finding["code"].as_str()?,
            finding["title"].as_str()?,
            finding["impact"].as_str()?,
            finding["recommendation"].as_str()?,
        )
        .ok()?;
    }
    let activity = base["logs"]["failedActivity"].as_array()?;
    if !activity.is_empty() {
        text.push_str("\n\nRecent failed activity (closed sample only):");
    }
    for entry in activity {
        let code = entry["errorCode"].as_str()?;
        write!(
            text,
            "\n{} {}",
            entry["ts"].as_str().unwrap_or("Unknown time"),
            entry["tool"].as_str()?
        )
        .ok()?;
        if !code.is_empty() {
            write!(text, " [code={code}]").ok()?;
        }
        write!(text, ": {}", entry["error"].as_str()?).ok()?;
    }
    (text.len() <= 8192).then_some(text)
}

fn unavailable() -> (u16, Value) {
    (
        503,
        json!({
            "ok":false,
            "errorCode":"diagnostics_unavailable",
            "error":"The approved closed failed-activity capture is unavailable. No verified activity snapshot was read.",
            "title":"Troubleshooting info is unavailable",
            "recovery":{
                "message":"Refresh the dashboard. Restart Rel.AI if the troubleshooting page still does not load.",
                "actionLabel":"Open Connection","href":"#settings/connection","retryable":true,
            },
        }),
    )
}
