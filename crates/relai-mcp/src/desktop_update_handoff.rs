//! Private desktop updater: Windows install handoff, Linux package support,
//! and Windows/Linux check time. Only the shell selects cwd. No path, guard clock,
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

#[cfg(any(
    windows,
    all(target_os = "linux", feature = "desktop-window-session"),
    test
))]
#[path = "desktop_build_status.rs"]
pub(super) mod build_status;
#[cfg(any(windows, test))]
#[path = "desktop_diagnostic_export.rs"]
pub(super) mod diagnostic_export;
#[cfg(any(all(windows, feature = "desktop-window-session"), test))]
#[path = "desktop_window_session/lifecycle_state.rs"]
pub(super) mod lifecycle_state;
#[cfg(any(all(windows, feature = "desktop-window-session"), test))]
#[path = "desktop_window_session/notification_preferences.rs"]
pub(super) mod notification_preferences;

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
    Complete {
        previous: TimingHistory,
    },
    Guard {
        updated: bool,
    },
    Read {},
    Clear {},
    #[cfg(all(target_os = "linux", feature = "desktop-window-session"))]
    CheckSupport {
        app_image: bool,
    },
    ReadCheck {},
    SaveCheck {
        last_check_at: u64,
    },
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

const TIMED_PHASES: [(&str, &str); 6] = [
    ("preparing", "preparingMs"),
    ("stopping", "stoppingMs"),
    ("closing", "closingMs"),
    ("installing", "installingMs"),
    ("starting", "startingMs"),
    ("complete", "completeMs"),
];

/// The original Rust guard's observation may supply timing only when the
/// marker disappeared. It cannot establish a path, phase write, or clock.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TimingHistory {
    phase: String,
    started_at: String,
    events: BTreeMap<String, String>,
}

impl TimingHistory {
    fn verify(&self) -> io::Result<()> {
        if !PHASES.contains(&self.phase.as_str())
            || (!self.started_at.is_empty() && millis(&self.started_at).is_none())
            || self
                .events
                .iter()
                .any(|(phase, at)| !PHASES.contains(&phase.as_str()) || millis(at).is_none())
        {
            return Err(invalid());
        }
        Ok(())
    }
}

fn install_timing(
    phase: &str,
    started_at: &str,
    events: &BTreeMap<String, String>,
    now: u64,
) -> BTreeMap<&'static str, u64> {
    let started = millis(started_at);
    let event_ms = |key: &str| {
        events.get(key).and_then(|value| millis(value)).or_else(|| {
            if key == "preparing" || key == phase {
                started
            } else {
                None
            }
        })
    };
    let completed = event_ms("complete");
    let mut timing = BTreeMap::from([(
        "totalMs",
        started
            .or_else(|| event_ms("preparing"))
            .and_then(|start| completed.unwrap_or(now).checked_sub(start))
            .unwrap_or(0),
    )]);
    let ordered: Vec<_> = TIMED_PHASES
        .iter()
        .filter_map(|&(key, label)| event_ms(key).map(|at| (label, at)))
        .collect();
    for (index, &(label, at)) in ordered.iter().enumerate() {
        let end = ordered
            .get(index + 1)
            .map(|&(_, next)| next)
            .unwrap_or(if phase == "complete" { at } else { now });
        if let Some(duration) = end.checked_sub(at) {
            timing.insert(label, duration);
        }
    }
    timing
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

#[cfg(windows)]
fn directory_handle(path: &Path) -> io::Result<fs::File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    let dir = fs::OpenOptions::new()
        .read(true)
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let meta = dir.metadata()?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(invalid());
    }
    Ok(dir)
}

// Diagnostics and update-check persistence share the same userData owner.
// Hold every directory against rename and reject junctions, including parents.
#[cfg(windows)]
fn pin_profile(profile: &Path) -> io::Result<Vec<File>> {
    use std::path::{Component, Prefix};
    if !profile.is_absolute()
        || profile.parent().is_none()
        || !matches!(profile.components().next(), Some(Component::Prefix(prefix))
        if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
    {
        return Err(invalid());
    }
    profile
        .ancestors()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .skip(1)
        .map(directory_handle)
        .collect()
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

fn read_bytes(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let Some(file) = existing(path)? else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(invalid());
    }
    Ok(Some(bytes))
}

fn read(path: &Path) -> io::Result<Option<Marker>> {
    let Some(bytes) = read_bytes(path)? else {
        return Ok(None);
    };
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(value) if value.is_object() => Ok(Some(Marker::from_stock(&value))),
        Ok(_) => Ok(None),
        Err(_) => {
            clear(path)?;
            Ok(None)
        }
    }
}

fn publish(path: &Path, value: &impl Serialize, staged: impl FnOnce()) -> io::Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    publish_bytes(path, &bytes, staged)
}

fn publish_bytes(path: &Path, bytes: &[u8], staged: impl FnOnce()) -> io::Result<()> {
    let dir = path.parent().ok_or_else(invalid)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    staged();
    // Do not replace an unrelated link, and never truncate a live marker.
    drop(existing(path)?);
    file.persist(path)?;
    #[cfg(unix)]
    File::open(dir)?.sync_all()?;
    Ok(())
}

// Only lastCheckAt leaves the fixed timestamp store. Missing primary means
// never checked, even if a backup exists. Restore a readable backup only for
// a malformed primary, without first copying the bad primary over the backup.
fn check_time(profile: &Path, save: Option<u64>, staged: impl FnOnce()) -> io::Result<Value> {
    const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
    #[cfg(windows)]
    let _profile = pin_profile(profile)?;
    let path = profile.join("update-state.json");
    let backup = profile.join("update-state.json.bak");
    let current = read_bytes(&path)?;
    if let Some(time) = save {
        if time > MAX_SAFE_INTEGER {
            return Err(invalid());
        }
        let state = json!({"lastCheckAt":time});
        if let Some(bytes) = current {
            // Exact bytes, including a legacy compact file and its trailing LF.
            publish_bytes(&backup, &bytes, || {})?;
        }
        publish(&path, &state, staged)?;
        return Ok(state);
    }
    let Some(bytes) = current else {
        return Ok(json!({"lastCheckAt":0}));
    };
    let state = match serde_json::from_slice::<Value>(&bytes) {
        Ok(value) => value,
        Err(_) => {
            let Some(value) =
                read_bytes(&backup)?.and_then(|saved| serde_json::from_slice::<Value>(&saved).ok())
            else {
                return Ok(json!({"lastCheckAt":0}));
            };
            publish(&path, &value, staged)?;
            value
        }
    };
    if state.is_null() {
        return Err(invalid());
    }
    let field = &state["lastCheckAt"];
    let time = field
        .as_u64()
        .or_else(|| field.as_str()?.trim().parse::<u64>().ok())
        .filter(|time| *time <= MAX_SAFE_INTEGER)
        .unwrap_or(0);
    Ok(json!({"lastCheckAt":time}))
}

fn mark(
    path: &Path,
    phase: &str,
    message: &str,
    staged: impl FnOnce(),
) -> io::Result<Option<Marker>> {
    let Some(mut marker) = read(path)? else {
        return Ok(None);
    };
    marker.mark(phase, message)?;
    publish(path, &marker, staged)?;
    Ok(Some(marker))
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
        Request::Mark { phase, message } => Ok(json!(mark(&path, &phase, &message, staged)?)),
        Request::Complete { previous } => {
            previous.verify()?;
            // One ordered pipe turn and one existing atomic mark; no re-read
            // or second clock/file authority is needed after publication.
            let marker = mark(&path, "complete", "", staged)?;
            let (target, timing) = if let Some(marker) = marker {
                let now = millis(&marker.updated_at).ok_or_else(invalid)?;
                let timing = install_timing(&marker.phase, &marker.started_at, &marker.events, now);
                (Some(marker.target_version), timing)
            } else {
                let timing = install_timing(
                    &previous.phase,
                    &previous.started_at,
                    &previous.events,
                    relai_config_domain::epoch_millis()?,
                );
                (None, timing)
            };
            Ok(json!({"targetVersion":target,"timing":timing}))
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
        // The journal/profile interface never selects package resources.
        #[cfg(all(target_os = "linux", feature = "desktop-window-session"))]
        Request::CheckSupport { .. } => Err(invalid()),
        Request::ReadCheck {} => check_time(profile, None, staged),
        Request::SaveCheck { last_check_at } => check_time(profile, Some(last_check_at), staged),
    }
}

fn read_request() -> io::Result<Request> {
    let mut input = Vec::new();
    io::stdin().lock().take(LIMIT + 1).read_to_end(&mut input)?;
    if input.len() as u64 > LIMIT {
        return Err(invalid());
    }
    serde_json::from_slice(&input).map_err(|_| invalid())
}

#[cfg(feature = "desktop-update-handoff")]
pub(super) fn serve() -> io::Result<()> {
    let request = read_request()?;
    let result = handle(&std::env::current_dir()?, request, || {})?;
    serde_json::to_writer(io::stdout().lock(), &result)?;
    Ok(())
}

#[cfg(all(target_os = "linux", feature = "desktop-window-session"))]
fn linux_update_supported(resources: &Path, app_image: bool) -> bool {
    // APPIMAGE is only a presence signal. Never open or copy its value.
    app_image
        || read_bytes(&resources.join("package-type"))
            .ok()
            .flatten()
            .is_some_and(|bytes| {
                std::str::from_utf8(&bytes).is_ok_and(|text| {
                    relai_config_domain::config::trim(text).eq_ignore_ascii_case("deb")
                })
            })
}

#[cfg(all(target_os = "linux", feature = "desktop-window-session"))]
pub(super) fn serve_check_time() -> io::Result<()> {
    // Stay on the inherited directory, even across a rename. The absolute
    // spelling also keeps tempfile from resolving the profile cwd by name.
    let cwd = Path::new("/proc/self/cwd/.");
    let result = match read_request()? {
        Request::CheckSupport { app_image } => {
            // Only the fixed sibling in this desktop package is eligible,
            // never a marker in the caller's profile or a supplied path.
            if std::env::current_exe()?
                != std::env::current_dir()?.join("bin/relai-native/desktop-backend/relai-mcp")
            {
                return Err(invalid());
            }
            json!({"supported":linux_update_supported(cwd, app_image)})
        }
        request @ (Request::ReadCheck {} | Request::SaveCheck { .. }) => {
            handle(cwd, request, || {})?
        }
        _ => return Err(invalid()),
    };
    let mut reply = io::stdout().lock();
    serde_json::to_writer(&mut reply, &result)?;
    reply.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_completion_timing_preserves_sparse_and_clock_reversed_phases() {
        let started = "2026-09-24T12:00:00.000Z";
        let now = millis(started).unwrap();
        let events = BTreeMap::from([
            ("stopping".into(), "2026-09-24T12:00:05.000Z".into()),
            ("complete".into(), "2026-09-24T12:00:12.000Z".into()),
        ]);
        assert_eq!(
            json!(install_timing("complete", started, &events, now + 15_000)),
            json!({"totalMs":12000,"preparingMs":5000,"stoppingMs":7000,"completeMs":0})
        );
        let empty = BTreeMap::new();
        assert_eq!(
            json!(install_timing("preparing", started, &empty, now + 42)),
            json!({"totalMs":42,"preparingMs":42})
        );
        assert_eq!(
            json!(install_timing("preparing", started, &empty, now - 1)),
            json!({"totalMs":0})
        );
        assert_eq!(
            json!(install_timing("complete", "", &empty, now)),
            json!({"totalMs":0})
        );
        let legacy = BTreeMap::from([("preparing".into(), started.to_owned())]);
        assert_eq!(
            json!(install_timing("complete", "", &legacy, now + 42)),
            json!({"totalMs":42,"preparingMs":0})
        );
    }

    #[cfg(all(target_os = "linux", feature = "desktop-window-session"))]
    #[test]
    fn linux_support_uses_presence_or_the_fixed_deb_marker_only() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let file = dir.join("package-type");
        assert!(!linux_update_supported(dir, false));
        assert!(linux_update_supported(dir, true));
        for (value, expected) in [
            ("deb\n", true),
            ("\u{feff} DeB \r\n", true),
            ("rpm", false),
            ("debian", false),
            ("\u{85}deb", false),
        ] {
            fs::write(&file, value).unwrap();
            assert_eq!(linux_update_supported(dir, false), expected);
        }
        fs::write(&file, "deb").unwrap();
        let other = dir.join("other");
        fs::hard_link(&file, &other).unwrap();
        assert!(!linux_update_supported(dir, false));
        fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(&other, &file).unwrap();
        assert!(!linux_update_supported(dir, false));
        assert!(linux_update_supported(dir, true));
        assert_eq!(fs::read(&other).unwrap(), b"deb");
        assert!(handle(dir, Request::CheckSupport { app_image: true }, || {}).is_err());
    }

    #[test]
    fn check_time_recovers_only_corruption_and_publishes_backup_first() {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path();
        let state = profile.join("update-state.json");
        let backup = profile.join("update-state.json.bak");
        let read = || handle(profile, Request::ReadCheck {}, || {}).unwrap();
        let previous = b"{\"lastCheckAt\":456}\n";
        fs::write(&backup, previous).unwrap();
        assert_eq!(read(), json!({"lastCheckAt":0}));
        assert!(!state.exists());
        fs::write(&state, b"{").unwrap();
        assert_eq!(read(), json!({"lastCheckAt":456}));
        assert_eq!(fs::read(&backup).unwrap(), previous);
        assert_eq!(fs::read(&state).unwrap(), b"{\n  \"lastCheckAt\": 456\n}\n");
        fs::write(&state, previous).unwrap();
        let result = handle(profile, Request::SaveCheck { last_check_at: 789 }, || {
            assert_eq!(fs::read(&state).unwrap(), previous);
            assert_eq!(fs::read(&backup).unwrap(), previous);
        })
        .unwrap();
        assert_eq!(result, json!({"lastCheckAt":789}));
        assert_eq!(read(), result);
        assert_eq!(fs::read(&state).unwrap(), b"{\n  \"lastCheckAt\": 789\n}\n");
        fs::write(&state, b"{").unwrap();
        fs::write(&backup, b"[").unwrap();
        assert_eq!(read(), json!({"lastCheckAt":0}));
        assert_eq!(fs::read(&state).unwrap(), b"{");
        assert_eq!(fs::read(&backup).unwrap(), b"[");
        assert_eq!(fs::read_dir(profile).unwrap().count(), 2);
    }

    #[test]
    fn check_time_rejects_links_overflow_and_unrelated_fields() {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path();
        let state = profile.join("update-state.json");
        let backup = profile.join("update-state.json.bak");
        let foreign = profile.join("unrelated.json");
        let save = |last_check_at| handle(profile, Request::SaveCheck { last_check_at }, || {});
        let original = b"{\"lastCheckAt\":123}";
        fs::write(&foreign, original).unwrap();
        fs::hard_link(&foreign, &state).unwrap();
        assert!(handle(profile, Request::ReadCheck {}, || {}).is_err());
        assert!(save(123).is_err());
        fs::remove_file(&state).unwrap();
        fs::write(&state, original).unwrap();
        fs::hard_link(&foreign, &backup).unwrap();
        assert!(save(987).is_err());
        assert_eq!(fs::read(&state).unwrap(), original);
        assert_eq!(fs::read(&foreign).unwrap(), original);
        fs::remove_file(&backup).unwrap();
        assert!(save(u64::MAX).is_err());
        assert!(!backup.exists());
        assert!(serde_json::from_str::<Request>(r#"{"op":"readCheck","path":"other"}"#).is_err());
        assert!(
            serde_json::from_str::<Request>(r#"{"op":"saveCheck","lastCheckAt":1,"file":"../"}"#)
                .is_err()
        );
        fs::write(&state, vec![b' '; LIMIT as usize + 1]).unwrap();
        assert!(save(234).is_err());
        assert!(!backup.exists());
        assert_eq!(fs::read_dir(profile).unwrap().count(), 2);
    }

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
