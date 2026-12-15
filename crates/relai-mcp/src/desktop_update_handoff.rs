//! Windows updater handoff for the private desktop backend. The shell selects
//! the profile as cwd before taking the single-instance lock. No path, clock,
//! liveness override, executable, or update URL is accepted over this pipe.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

#[cfg(windows)]
#[path = "desktop_window_session/windows_links.rs"]
mod windows_links;

#[cfg(any(windows, test))]
#[path = "desktop_build_status.rs"]
pub(super) mod build_status;
#[cfg(any(windows, test))]
#[path = "desktop_diagnostic_export.rs"]
pub(super) mod diagnostic_export;

const FILE: &str = "update-installing.json";
const LIMIT: u64 = 16 * 1024;
const PHASES: [&str; 7] = [
    "preparing",
    "stopping",
    "closing",
    "installing",
    "starting",
    "complete",
    "failed",
];

#[derive(Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Request {
    Create {
        source_pid: u32,
        target_version: String,
    },
    Mark {
        phase: String,
        message: String,
    },
    Guard {
        updated: bool,
    },
    Read {},
    Clear {},
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Marker {
    schema_version: u64,
    target_version: String,
    phase: String,
    started_at: String,
    updated_at: String,
    source_pid: u32,
    message: String,
    events: BTreeMap<String, String>,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid update handoff")
}

fn bounded(text: &str, units: usize) -> String {
    let mut left = units;
    text.trim()
        .chars()
        .take_while(|c| {
            if c.len_utf16() > left {
                return false;
            }
            left -= c.len_utf16();
            true
        })
        .collect()
}

fn version(value: &str) -> String {
    let text = value.trim();
    bounded(text.strip_prefix(['v', 'V']).unwrap_or(text), 80)
}

fn message(value: &str) -> String {
    let mut control = false;
    let text: String = value
        .chars()
        .filter_map(|c| {
            let previous = control;
            control = matches!(c, '\r' | '\n' | '\t');
            if control {
                (!previous).then_some(' ')
            } else {
                Some(c)
            }
        })
        .collect();
    bounded(&text, 240)
}

// Both the original schema-1 marker and the schema-2 writer use
// Date.toISOString() with canonical UTC milliseconds.
fn millis(s: &str) -> Option<u64> {
    if !s.is_ascii()
        || s.len() != 24
        || !s
            .bytes()
            .zip(b"0000-00-00T00:00:00.000Z")
            .all(|(c, &pattern)| {
                if pattern == b'0' {
                    c.is_ascii_digit()
                } else {
                    c == pattern
                }
            })
    {
        return None;
    }
    let year = s[..4].parse::<u64>().ok()?;
    let month = s[5..7].parse::<usize>().ok()?;
    let day = s[8..10].parse::<u64>().ok()?;
    let hour = s[11..13].parse::<u64>().ok()?;
    let minute = s[14..16].parse::<u64>().ok()?;
    let second = s[17..19].parse::<u64>().ok()?;
    let ms = s[20..23].parse::<u64>().ok()?;
    if year < 1970 || !(1..=12).contains(&month) || hour >= 24 || minute >= 60 || second >= 60 {
        return None;
    }
    let leaps = |y: u64| y / 4 - y / 100 + y / 400;
    let months = [
        31,
        28 + leaps(year) - leaps(year - 1),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if day == 0 || day > months[month - 1] {
        return None;
    }
    let days = (year - 1970) * 365 + leaps(year - 1) - leaps(1969)
        + months[..month - 1].iter().sum::<u64>()
        + day
        - 1;
    Some((((days * 24 + hour) * 60 + minute) * 60 + second) * 1000 + ms)
}

fn timestamp(value: &Value) -> Option<String> {
    let s = value.as_str()?.trim();
    millis(s).map(|_| s.to_owned())
}

impl Marker {
    fn from_stock(value: &Value) -> Self {
        let started_at = timestamp(&value["startedAt"]).unwrap_or_default();
        let updated_at = timestamp(&value["updatedAt"]).unwrap_or_else(|| started_at.clone());
        let phase = value["phase"]
            .as_str()
            .filter(|p| PHASES.contains(p))
            .unwrap_or("preparing");
        let mut events: BTreeMap<String, String> = PHASES
            .iter()
            .filter_map(|&p| timestamp(&value["events"][p]).map(|t| (p.to_owned(), t)))
            .collect();
        if !started_at.is_empty() {
            for p in ["preparing", phase] {
                events
                    .entry(p.to_owned())
                    .or_insert_with(|| started_at.clone());
            }
        }
        Self {
            schema_version: value["schemaVersion"].as_u64().unwrap_or(1).max(1),
            target_version: version(value["targetVersion"].as_str().unwrap_or_default()),
            phase: phase.to_owned(),
            started_at,
            updated_at,
            source_pid: value["sourcePid"]
                .as_u64()
                .and_then(|n| n.try_into().ok())
                .unwrap_or(0),
            message: message(value["message"].as_str().unwrap_or_default()),
            events,
        }
    }

    fn mark(&mut self, phase: &str, note: &str) -> io::Result<()> {
        if !PHASES.contains(&phase) {
            return Err(invalid());
        }
        self.schema_version = 2;
        self.phase = phase.to_owned();
        self.message = message(note);
        self.updated_at = relai_config_domain::iso_now()?;
        if self.started_at.is_empty() {
            self.started_at.clone_from(&self.updated_at);
        }
        self.events
            .entry(self.phase.clone())
            .or_insert_with(|| self.updated_at.clone());
        Ok(())
    }

    fn decision(&self, updated: bool, now: u64) -> &'static str {
        let installer = match self.phase.as_str() {
            "complete" => return "terminal_complete",
            "failed" => return "terminal_failed",
            _ if updated => return "updated_launch",
            "installing" | "starting" => true,
            _ => false,
        };
        let ttl = if installer { 60 * 60_000 } else { 5 * 60_000 };
        if millis(&self.started_at).is_none_or(|start| now.saturating_sub(start) > ttl) {
            return "stale_marker";
        }
        if !installer && self.source_pid > 0 && !alive(self.source_pid) {
            return "source_process_exited";
        }
        "update_in_progress"
    }
}

#[cfg(windows)]
fn alive(pid: u32) -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, WAIT_TIMEOUT},
        System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    };
    // SAFETY: non-inheritable wait-only handle, zero timeout. No modification
    // of the source process. Access denied counts as alive as in process.kill(pid, 0).
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if process.is_null() {
            return io::Error::last_os_error().kind() == io::ErrorKind::PermissionDenied;
        }
        let result = WaitForSingleObject(process, 0);
        CloseHandle(process);
        result == WAIT_TIMEOUT
    }
}

#[cfg(unix)]
fn alive(pid: u32) -> bool {
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    // SAFETY: signal zero checks existence only, never sends a signal.
    pid > 0
        && (unsafe { libc::kill(pid, 0) } == 0
            || io::Error::last_os_error().kind() == io::ErrorKind::PermissionDenied)
}

fn existing(path: &Path) -> io::Result<Option<File>> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(invalid());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 || !windows_links::single_file(&file)? {
            return Err(invalid());
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return Err(invalid());
        }
    }
    Ok(Some(file))
}

fn clear(path: &Path) -> io::Result<bool> {
    if existing(path)?.is_none() {
        return Ok(false);
    }
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn read(path: &Path) -> io::Result<Option<Marker>> {
    let Some(file) = existing(path)? else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(invalid());
    }
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(value) if value.is_object() => Ok(Some(Marker::from_stock(&value))),
        Ok(_) => Ok(None),
        Err(_) => {
            clear(path)?;
            Ok(None)
        }
    }
}

fn publish(path: &Path, marker: &Marker, staged: impl FnOnce()) -> io::Result<()> {
    let dir = path.parent().ok_or_else(invalid)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&mut file, marker)?;
    file.write_all(b"\n")?;
    file.as_file().sync_all()?;
    staged();
    // Do not replace an unrelated link, and never truncate a live marker.
    drop(existing(path)?);
    file.persist(path)?;
    #[cfg(unix)]
    File::open(dir)?.sync_all()?;
    Ok(())
}

fn handle(profile: &Path, request: Request, staged: impl FnOnce()) -> io::Result<Value> {
    let meta = fs::symlink_metadata(profile)?;
    if !meta.is_dir() {
        return Err(invalid());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(invalid());
        }
    }
    let path = profile.join(FILE);
    match request {
        Request::Create {
            source_pid,
            target_version,
        } => {
            if source_pid == 0 {
                return Err(invalid());
            }
            let now = relai_config_domain::iso_now()?;
            let marker = Marker {
                schema_version: 2,
                target_version: version(&target_version),
                phase: "preparing".into(),
                started_at: now.clone(),
                updated_at: now.clone(),
                source_pid,
                message: String::new(),
                events: BTreeMap::from([("preparing".into(), now)]),
            };
            publish(&path, &marker, staged)?;
            Ok(json!(marker))
        }
        Request::Mark { phase, message } => {
            let Some(mut marker) = read(&path)? else {
                return Ok(Value::Null);
            };
            marker.mark(&phase, &message)?;
            publish(&path, &marker, staged)?;
            Ok(json!(marker))
        }
        Request::Guard { updated } => {
            let Some(mut marker) = read(&path)? else {
                return Ok(json!({"blocked":false,"marker":null,"reason":""}));
            };
            let reason = marker.decision(updated, relai_config_domain::epoch_millis()?);
            match reason {
                "update_in_progress" => (),
                "updated_launch" => {
                    marker.mark("starting", "")?;
                    publish(&path, &marker, staged)?;
                }
                _ => {
                    clear(&path)?;
                }
            }
            Ok(json!({"blocked":reason=="update_in_progress","marker":marker,"reason":reason}))
        }
        Request::Read {} => Ok(json!(read(&path)?)),
        Request::Clear {} => Ok(json!(clear(&path)?)),
    }
}

pub(super) fn serve() -> io::Result<()> {
    let mut input = Vec::new();
    io::stdin().lock().take(LIMIT + 1).read_to_end(&mut input)?;
    if input.len() as u64 > LIMIT {
        return Err(invalid());
    }
    let request: Request = serde_json::from_slice(&input).map_err(|_| invalid())?;
    let result = handle(&std::env::current_dir()?, request, || {})?;
    serde_json::to_writer(io::stdout().lock(), &result)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prior_complete_marker_until_publish() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let create = Request::Create {
            source_pid: std::process::id(),
            target_version: "v1.1.4".into(),
        };
        handle(path, create, || {}).unwrap();
        for (request, previous, next) in [
            (
                Request::Mark {
                    phase: "stopping".into(),
                    message: String::new(),
                },
                "preparing",
                "stopping",
            ),
            (Request::Guard { updated: true }, "stopping", "starting"),
        ] {
            let before = fs::read(path.join(FILE)).unwrap();
            let mut observed = false;
            handle(path, request, || {
                let response = handle(path, Request::Guard { updated: false }, || {
                    panic!("reader wrote")
                })
                .unwrap();
                assert_eq!(response["blocked"], true);
                assert_eq!(response["marker"]["phase"], previous);
                assert_eq!(fs::read(path.join(FILE)).unwrap(), before);
                observed = true;
            })
            .unwrap();
            assert!(observed);
            assert_eq!(read(&path.join(FILE)).unwrap().unwrap().phase, next);
        }
    }

    #[test]
    fn stale_boundaries() {
        let mut marker =
            Marker::from_stock(&json!({"schemaVersion":1,"startedAt":"2024-02-29T12:00:00.000Z"}));
        let start = millis(&marker.started_at).unwrap();
        assert_eq!(start, 1_709_208_000_000);
        assert_eq!(marker.phase, "preparing");
        for phase in ["preparing", "stopping", "closing", "installing", "starting"] {
            marker.phase = phase.into();
            let ttl = if matches!(phase, "installing" | "starting") {
                3_600_000
            } else {
                300_000
            };
            assert_eq!(marker.decision(false, start + ttl), "update_in_progress");
            assert_eq!(marker.decision(false, start + ttl + 1), "stale_marker");
            assert_eq!(marker.decision(true, start + ttl + 1), "updated_launch");
        }
        marker.started_at = "2026-02-29T12:00:00.000Z".into();
        assert_eq!(marker.decision(false, start), "stale_marker");
        for phase in ["complete", "failed"] {
            marker.phase = phase.into();
            assert_eq!(marker.decision(true, start), format!("terminal_{phase}"));
        }
    }

    #[test]
    fn no_override_or_linked_state() {
        for input in [
            r#"{"op":"guard","updated":false,"nowMs":0}"#,
            r#"{"op":"read","path":"other"}"#,
            r#"{"op":"guard","updated":false,"isProcessAlive":false}"#,
            r#"{"op":"clear","root":"."}"#,
        ] {
            assert!(serde_json::from_str::<Request>(input).is_err());
        }
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("unrelated");
        fs::write(&original, b"unchanged").unwrap();
        fs::hard_link(&original, dir.path().join(FILE)).unwrap();
        for request in [
            Request::Read {},
            Request::Clear {},
            Request::Create {
                source_pid: std::process::id(),
                target_version: String::new(),
            },
        ] {
            assert!(handle(dir.path(), request, || {}).is_err());
            assert_eq!(fs::read(&original).unwrap(), b"unchanged");
            assert_eq!(fs::read(dir.path().join(FILE)).unwrap(), b"unchanged");
        }
    }
}
