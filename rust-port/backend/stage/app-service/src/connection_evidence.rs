//! Static, synthetic projection of three Rel.AI 1.3.0 connection snapshots.
//! No credential files, profile discovery, network, authorization or mutation.
use crate::{config::trim, onboarding::Store};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use std::{
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::Path,
};

const MARKER: &str = ".relai-1.3.0-connection-evidence.json";
const PROFILE: &str = "connection-summary.json";
const DESKTOP: &str = "desktop-status.json";
const MCP: &str = "mcp-connection.json";
const LIMIT: usize = 256 * 1024;
const RECENT_MS: u64 = 120_000;

fn bad() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Incomplete or unsafe synthetic connection evidence.",
    )
}
fn unavailable() -> Value {
    json!({"syntheticFixture":true,"snapshotAvailable":false,"evidence":"incomplete_or_foreign_snapshot","liveConnectionVerified":false})
}
fn synthetic_id(value: &str, prefix: &str) -> bool {
    value
        .strip_prefix(prefix)
        .is_some_and(|s| (16..=64).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_hexdigit()))
}

fn synthetic_tunnel(value: &str) -> bool {
    const PREFIX: &str = "tunnel_fixture_non_live_";
    // Preserve explicit archived synthetic hex captures as well as the exact
    // 32-byte canonical base64url IDs minted by the Rust launcher fixture.
    synthetic_id(value, PREFIX)
        || value.strip_prefix(PREFIX).is_some_and(|tail| {
            tail.len() == 43
                && URL_SAFE_NO_PAD
                    .decode(tail)
                    .is_ok_and(|id| id.len() == 32 && URL_SAFE_NO_PAD.encode(id) == tail)
        })
}

/// The snapshot directory stays pinned while the four fixed state files
/// are opened relative to it. Symlink/fifo/hardlink/public-file evidence is
/// unusable. There is no recovery write and no .bak fallback.
struct Snapshot {
    dir: File,
    uid: u32,
}
impl Snapshot {
    fn open(root: &Path) -> io::Result<Self> {
        if root.to_str().is_none() || !root.is_absolute() || !fs::symlink_metadata(root)?.is_dir() {
            return Err(bad());
        }
        let root = Store::open(root)?.root;
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(root)?;
        let m = dir.metadata()?;
        // SAFETY: geteuid reads the current process identity and takes no arguments.
        let uid = unsafe { libc::geteuid() };
        if !m.is_dir() || m.uid() != uid || m.mode() & 0o077 != 0 {
            return Err(bad());
        }
        Ok(Self { dir, uid })
    }
    fn read(&self, name: &'static str) -> io::Result<Value> {
        let name = CString::new(name).map_err(io::Error::other)?;
        // SAFETY: the directory fd stays borrowed; name is a fixed NUL-
        // terminated component. No creation flag or optional mode is passed.
        let fd = unsafe {
            libc::openat(
                self.dir.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: this is a new fd returned by openat; transfer ownership once.
        let file = unsafe { File::from_raw_fd(fd) };
        let m = file.metadata()?;
        if !m.is_file() || m.mode() & 0o077 != 0 || m.uid() != self.uid || m.nlink() != 1 {
            return Err(bad());
        }
        let mut bytes = Vec::new();
        file.take((LIMIT + 1) as u64).read_to_end(&mut bytes)?;
        if bytes.len() > LIMIT {
            return Err(bad());
        }
        let data: Value = serde_json::from_slice(&bytes)?;
        if !data.is_object() {
            return Err(bad());
        }
        Ok(data)
    }
    fn envelope(&self, name: &'static str, id: &str) -> io::Result<Value> {
        let mut value = self.read(name)?;
        if value["captureId"] != id || value["format"] != 1 || !value["record"].is_object() {
            return Err(bad());
        }
        Ok(value["record"].take())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Local {
    Running,
    Starting,
    Stopped,
    Failed,
}
impl Local {
    fn text(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Starting => "starting",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Public {
    Available,
    Degraded,
    Connecting,
    Unavailable,
    Disabled,
}
impl Public {
    fn text(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Degraded => "degraded",
            Self::Connecting => "connecting",
            Self::Unavailable => "unavailable",
            Self::Disabled => "disabled",
        }
    }
}

fn release_transport(desktop: &Value) -> io::Result<(Local, Public)> {
    // Direct projection of contracts/connection.ts in 1.3.0; display retry
    // timestamps/text are excluded because they aren't readiness evidence.
    let local = if desktop["serverRunning"] == true {
        Local::Running
    } else if desktop["starting"] == true {
        Local::Starting
    } else if matches!(
        desktop["errorCode"].as_str().map(trim),
        Some(
            "configuration_invalid"
                | "local_service_start_failed"
                | "local_service_stop_failed"
                | "local_port_in_use"
        )
    ) {
        Local::Failed
    } else {
        Local::Stopped
    };
    let mut states = vec![desktop["tunnelStatus"].as_str().unwrap_or("")];
    if let Some(peers) = desktop["additionalTunnelStatuses"].as_array() {
        if peers.len() > 16 {
            return Err(bad());
        }
        for p in peers
            .iter()
            .filter(|p| p.is_object() && p["enabled"] != false)
        {
            states.push(p["state"].as_str().unwrap_or(""));
        }
    }
    let endpoint = if states.contains(&"running") {
        Public::Available
    } else if states.contains(&"degraded") {
        Public::Degraded
    } else if states.iter().any(|s| {
        matches!(
            *s,
            "starting" | "locally_ready" | "authenticating" | "connecting"
        )
    }) {
        Public::Connecting
    } else if states.contains(&"failed") {
        Public::Unavailable
    } else {
        Public::Disabled
    };
    Ok((local, endpoint))
}

// Only real ConnectionManager canonical UTC snapshot timestamps, plus null
// for unobserved fields. No platform, local-time or permissive string parsing.
fn utc_millis(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    if b.len() != 24
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || b[19] != b'.'
        || b[23] != b'Z'
    {
        return None;
    }
    let num = |start: usize, end: usize| -> Option<u64> {
        b[start..end].iter().try_fold(0, |n, &c| {
            c.is_ascii_digit().then(|| n * 10 + u64::from(c - b'0'))
        })
    };
    let year = num(0, 4)?;
    let month = num(5, 7)? as usize;
    let day = num(8, 10)?;
    let hour = num(11, 13)?;
    let min = num(14, 16)?;
    let sec = num(17, 19)?;
    let tail = num(20, 23)?;
    if year < 1970 || !(1..=12).contains(&month) || hour > 23 || min > 59 || sec > 59 {
        return None;
    }
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days = [
        31,
        if leap { 29 } else { 28 },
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
    if !(1..=days[month - 1]).contains(&day) {
        return None;
    }
    let count_leaps = |y| y / 4 - y / 100 + y / 400;
    let days_since = 365 * (year - 1970) + count_leaps(year - 1) - count_leaps(1969)
        + days[..month - 1].iter().sum::<u64>()
        + day
        - 1;
    let ms = ((days_since * 24 + hour) * 3600 + min * 60 + sec) * 1000 + tail;
    (ms > 0).then_some(ms)
}
fn observed(value: &Value, limit: u64) -> io::Result<Option<u64>> {
    if value.is_null() {
        return Ok(None);
    }
    let at = value
        .as_str()
        .and_then(utc_millis)
        .filter(|v| *v <= limit)
        .ok_or_else(bad)?;
    Ok(Some(at))
}

fn read_evidence(snapshot: &Snapshot) -> io::Result<Value> {
    let marker = snapshot.read(MARKER)?;
    if marker["format"] != 1
        || marker["sourceVersion"] != "1.3.0"
        || marker["scope"] != "synthetic-connection-evidence-no-live-agent"
    {
        return Err(bad());
    }
    let capture = marker["captureId"]
        .as_str()
        .filter(|s| synthetic_id(s, "capture_fixture_"))
        .ok_or_else(bad)?;
    let instance = marker["instanceId"]
        .as_str()
        .filter(|s| synthetic_id(s, "fixture_instance_"))
        .ok_or_else(bad)?;
    let profile = snapshot.envelope(PROFILE, capture)?;
    let desktop = snapshot.envelope(DESKTOP, capture)?;
    let mcp = snapshot.envelope(MCP, capture)?;
    if marker != snapshot.read(MARKER)?
        || mcp["serverInstanceId"] != instance
        || mcp["requestModel"] != "stateless"
        || profile["ok"] != true
    {
        return Err(bad());
    }
    let profile_tunnel = profile["tunnelId"].as_str().ok_or_else(bad)?;
    let configured = match profile["tunnelMode"].as_str() {
        Some("OpenAI Secure MCP Tunnel") if synthetic_tunnel(profile_tunnel) => true,
        Some("not configured") if profile_tunnel.is_empty() => false,
        _ => return Err(bad()),
    };
    if desktop["tunnelId"]
        .as_str()
        .is_some_and(|s| !s.is_empty() && s != profile_tunnel)
    {
        return Err(bad());
    }
    let bearer = match profile["token"].as_str() {
        Some("set") => true,
        Some("missing") => false,
        _ => return Err(bad()),
    };
    let (local, public) = release_transport(&desktop)?;
    let reported_ready = local == Local::Running && public == Public::Available;
    // Check release desktop DTO's recomputed state; never accept a stored
    // assertion that status/authentication are connected without raw evidence.
    let stored = &desktop["connectionState"];
    if stored["localService"]["status"] != local.text()
        || stored["publicEndpoint"]["status"] != public.text()
        || stored["chatgptReadiness"]["status"]
            != if reported_ready {
                "ready"
            } else {
                "unavailable"
            }
    {
        return Err(bad());
    }
    let capture_time = mcp["generatedAt"]
        .as_str()
        .and_then(utc_millis)
        .ok_or_else(bad)?;
    let auth = observed(&mcp["lastAuthenticatedAt"], capture_time)?;
    let failure = observed(&mcp["lastAuthenticationFailureAt"], capture_time)?;
    let success = observed(&mcp["lastSuccessfulRequestAt"], capture_time)?;
    let mode = mcp["lastAuthMode"].as_str().unwrap_or("");
    let release_auth = if auth.is_some() {
        match mode {
            "static_bearer" => "bearer_authorized",
            "local_no_auth" => "local_authorized",
            _ => "authorized",
        }
    } else if failure.is_some() {
        "authentication_failed"
    } else {
        "awaiting_authentication"
    };
    let newer_failure = failure.is_some_and(|time| auth.is_none_or(|prior| time >= prior));
    let recent_auth = auth.filter(|time| capture_time - time <= RECENT_MS);
    let evidence = if !configured {
        "not_configured"
    } else if public == Public::Degraded || desktop["tunnelStatus"] == "degraded" {
        "recovering"
    } else if !reported_ready {
        "configured_only"
    } else if newer_failure {
        "authentication_failed"
    } else if mcp["status"] != "ready"
        || mode != "static_bearer"
        || !bearer
        || recent_auth.is_none()
    {
        "endpoint_reported_ready"
    } else if success.is_some_and(|at| recent_auth.is_some_and(|authorized| at >= authorized))
        && mcp["lastRequestSucceeded"] == true
    {
        "fixture_successful_request_observed"
    } else {
        "fixture_bearer_observed"
    };
    Ok(json!({
        "syntheticFixture":true,"snapshotAvailable":true,"liveConnectionVerified":false,
        "configured":configured,"staticBearerConfigured":bearer,
        "localService":local.text(),"publicEndpoint":public.text(),
        "endpointReportedReady":reported_ready,"releaseAuthenticationStatus":release_auth,
        "evidence":evidence,
    }))
}

pub fn project(root: &Path) -> io::Result<Value> {
    let snapshot = Snapshot::open(root)?;
    Ok(read_evidence(&snapshot).unwrap_or_else(|_| unavailable()))
}
