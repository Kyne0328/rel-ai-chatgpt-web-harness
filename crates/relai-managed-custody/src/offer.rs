//! Linux normal-service owner IPC. Deliberately independent of MCP and read grants.
//! The caller adopts a private, inherited AF_UNIX socket *before* reading stdio.
//! This proves cooperating same-UID parent issuance, not a hostile sandbox or UI.
#![cfg(target_os = "linux")]

use serde_json::{Map, Value};
use std::io::{self, Read};
use std::mem::{MaybeUninit, size_of};
use std::os::fd::{AsRawFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

const MAX_ENVELOPE: usize = 4096;
const WINDOW: Duration = Duration::from_secs(2);
const REQUIRED: &[&str] = &[
    "schema",
    "direction",
    "workspace",
    "relPath",
    "indexSha256",
    "trackedBlobSha1",
    "beforeSha256",
    "afterSha256",
    "oldTextSha256",
    "newTextSha256",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerIntakeFault {
    WrongPeer,
    Framing,
    Invalid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Forward,
    VerifiedInverse,
}

/// Detached one-connection expectation. The owning integration still needs to
/// verify current root/parent/file/index, a private isolated worktree, and the
/// approved digest set before building any writer target. No path is opened here.
pub struct IssuedEdit {
    direction: Direction,
    workspace: String,
    rel_path: String,
    index_sha256: String,
    tracked_blob_sha1: String,
    before_sha256: String,
    after_sha256: String,
    old_text_sha256: String,
    new_text_sha256: String,
}

impl IssuedEdit {
    pub fn direction(&self) -> Direction {
        self.direction
    }

    pub fn workspace(&self) -> &str {
        &self.workspace
    }

    pub fn rel_path(&self) -> &str {
        &self.rel_path
    }

    pub fn index_sha256(&self) -> &str {
        &self.index_sha256
    }

    pub fn tracked_blob_sha1(&self) -> &str {
        &self.tracked_blob_sha1
    }

    pub fn before_sha256(&self) -> &str {
        &self.before_sha256
    }

    pub fn after_sha256(&self) -> &str {
        &self.after_sha256
    }

    pub fn old_text_sha256(&self) -> &str {
        &self.old_text_sha256
    }

    pub fn new_text_sha256(&self) -> &str {
        &self.new_text_sha256
    }
}

fn verify_parent(fd: BorrowedFd<'_>) -> Result<(), OwnerIntakeFault> {
    let mut data = MaybeUninit::<libc::ucred>::uninit();
    let mut size = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: valid socket descriptor, writable correctly sized ucred storage.
    let result = unsafe {
        libc::getsockopt(
            fd.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            data.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if result != 0 || size as usize != size_of::<libc::ucred>() {
        return Err(OwnerIntakeFault::WrongPeer);
    }
    // SAFETY: successful SO_PEERCRED filled exactly this ucred.
    let data = unsafe { data.assume_init() };
    // SAFETY: these process getters have no precondition.
    let (uid, effective, ppid) = unsafe { (libc::getuid(), libc::geteuid(), libc::getppid()) };
    if uid != effective || data.uid != uid || ppid <= 1 || data.pid != ppid {
        return Err(OwnerIntakeFault::WrongPeer);
    }
    Ok(())
}

fn close_on_exec(fd: BorrowedFd<'_>) -> Result<(), OwnerIntakeFault> {
    // SAFETY: F_GETFD reads flags from the open descriptor; F_SETFD sets them.
    unsafe {
        let n = fd.as_raw_fd();
        let flags = libc::fcntl(n, libc::F_GETFD);
        if n <= 2 || flags < 0 || libc::fcntl(n, libc::F_SETFD, flags | libc::FD_CLOEXEC) < 0 {
            return Err(OwnerIntakeFault::Framing);
        }
    }
    Ok(())
}

fn ascii_digest(s: &str, size: usize) -> bool {
    s.len() == size
        && s.bytes()
            .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
}

fn exact_field<'a>(m: &'a Map<String, Value>, k: &str) -> Result<&'a str, OwnerIntakeFault> {
    m.get(k)
        .and_then(Value::as_str)
        .ok_or(OwnerIntakeFault::Invalid)
}

fn parse_payload(data: &[u8]) -> Result<IssuedEdit, OwnerIntakeFault> {
    // Canonical JSON (serde_json object-key ordering, compact fields) rejects
    // duplicate keys and ambiguous representations before authority is used.
    let tree: Value = serde_json::from_slice(data).map_err(|_| OwnerIntakeFault::Invalid)?;
    if serde_json::to_vec(&tree).map_err(|_| OwnerIntakeFault::Invalid)? != data {
        return Err(OwnerIntakeFault::Invalid);
    }
    let m = tree.as_object().ok_or(OwnerIntakeFault::Invalid)?;
    if m.len() != REQUIRED.len()
        || REQUIRED.iter().any(|k| !m.contains_key(*k))
        || m.get("schema").and_then(Value::as_u64) != Some(1)
    {
        return Err(OwnerIntakeFault::Invalid);
    }
    let direction = match exact_field(m, "direction")? {
        "forward" => Direction::Forward,
        "verified-inverse" => Direction::VerifiedInverse,
        _ => return Err(OwnerIntakeFault::Invalid),
    };
    let workspace = exact_field(m, "workspace")?;
    if workspace.is_empty()
        || workspace.len() > 64
        || !workspace
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(OwnerIntakeFault::Invalid);
    }
    let rel_path = exact_field(m, "relPath")?;
    // Only a single root-level ordinary text leaf in this first admission;
    // caller must independently apply workspace privacy/protected-path rules.
    if rel_path.is_empty()
        || rel_path.len() > 120
        || !rel_path.as_bytes()[0].is_ascii_alphanumeric()
        || !rel_path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        || !(rel_path.ends_with(".txt") || rel_path.ends_with(".md"))
    {
        return Err(OwnerIntakeFault::Invalid);
    }
    let digest = |k, size| -> Result<String, OwnerIntakeFault> {
        let s = exact_field(m, k)?;
        ascii_digest(s, size)
            .then(|| s.into())
            .ok_or(OwnerIntakeFault::Invalid)
    };
    let claim = IssuedEdit {
        direction,
        workspace: workspace.into(),
        rel_path: rel_path.into(),
        index_sha256: digest("indexSha256", 64)?,
        tracked_blob_sha1: digest("trackedBlobSha1", 40)?,
        before_sha256: digest("beforeSha256", 64)?,
        after_sha256: digest("afterSha256", 64)?,
        old_text_sha256: digest("oldTextSha256", 64)?,
        new_text_sha256: digest("newTextSha256", 64)?,
    };
    if claim.before_sha256 == claim.after_sha256 || claim.old_text_sha256 == claim.new_text_sha256 {
        return Err(OwnerIntakeFault::Invalid);
    }
    Ok(claim)
}

/// A bounded parent-authenticated frame. Each existing role must separately
/// parse its canonical schema, pin its descriptors and enforce its lease.
pub struct VerifiedOwnerEnvelope(Vec<u8>);

impl VerifiedOwnerEnvelope {
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// Read one bounded envelope followed by actual peer write-close.
/// No stdio frames are consumed and no aliases, text, paths or digests are logged.
pub fn consume_verified_owner_envelope(
    mut peer: UnixStream,
) -> Result<VerifiedOwnerEnvelope, OwnerIntakeFault> {
    use std::os::fd::AsFd;
    close_on_exec(peer.as_fd())?;
    verify_parent(peer.as_fd())?;
    let end = Instant::now() + WINDOW;
    let mut result = Vec::new();
    let mut buf = [0_u8; 512];
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(OwnerIntakeFault::Framing);
        }
        peer.set_read_timeout(Some(left))
            .map_err(|_| OwnerIntakeFault::Framing)?;
        match peer.read(&mut buf) {
            Ok(0) => break,
            Ok(n) if result.len() + n <= MAX_ENVELOPE => result.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            _ => return Err(OwnerIntakeFault::Framing),
        }
    }
    verify_parent(peer.as_fd())?;
    Ok(VerifiedOwnerEnvelope(result))
}

pub fn consume_one(peer: UnixStream) -> Result<IssuedEdit, OwnerIntakeFault> {
    parse_payload(consume_verified_owner_envelope(peer)?.as_bytes())
}

/// Closed on timeout or after the first admitted Apply attempt. The stdio
/// driver calls preview_delivery only after the matching successful reply
/// was flushed. A parse/authorization/preflight refusal is not an attempt.
enum ConnectionPhase {
    AwaitingPreview,
    PreviewDelivered,
    Terminal,
}

pub struct OwnerEditConnection {
    claim: IssuedEdit,
    expires: Instant,
    phase: ConnectionPhase,
}

impl OwnerEditConnection {
    pub fn new(claim: IssuedEdit) -> Self {
        Self {
            claim,
            expires: Instant::now() + Duration::from_secs(120),
            phase: ConnectionPhase::AwaitingPreview,
        }
    }

    pub fn claim_for_request(&self) -> Option<&IssuedEdit> {
        (Instant::now() < self.expires && !matches!(self.phase, ConnectionPhase::Terminal))
            .then_some(&self.claim)
    }

    pub fn preview_delivery(&mut self) -> bool {
        if self.claim_for_request().is_none() {
            return false;
        }
        self.phase = ConnectionPhase::PreviewDelivered;
        true
    }

    pub fn allows_apply(&self) -> bool {
        self.claim_for_request().is_some()
            && matches!(self.phase, ConnectionPhase::PreviewDelivered)
    }

    /// Must be called only after full request and live scope admission, before
    /// the first potentially mutating IO. All outcomes, including lost replies
    /// and unknown effects, leave the approval consumed rather than replayable.
    pub fn consume_apply(&mut self) -> bool {
        if !self.allows_apply() {
            return false;
        }
        self.phase = ConnectionPhase::Terminal;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn good() -> Value {
        json!({
            "schema": 1,
            "direction": "forward",
            "workspace": "example-work",
            "relPath": "README.md",
            "indexSha256": "1".repeat(64),
            "trackedBlobSha1": "2".repeat(40),
            "beforeSha256": "3".repeat(64),
            "afterSha256": "4".repeat(64),
            "oldTextSha256": "5".repeat(64),
            "newTextSha256": "6".repeat(64),
        })
    }

    fn read(v: &Value) -> Result<IssuedEdit, OwnerIntakeFault> {
        parse_payload(&serde_json::to_vec(v).unwrap())
    }

    #[test]
    fn exact_canonical_forward_and_inverse_envelopes() {
        let mut v = good();
        let a = read(&v).unwrap_or_else(|_| panic!("valid explicit issuer claim withheld"));
        assert_eq!(a.direction, Direction::Forward);
        assert_eq!(a.rel_path, "README.md");
        v["direction"] = json!("verified-inverse");
        assert_eq!(read(&v).ok().unwrap().direction, Direction::VerifiedInverse);
        let mut apparent = serde_json::to_vec(&v).unwrap();
        apparent.push(b'\n');
        assert!(matches!(
            parse_payload(&apparent),
            Err(OwnerIntakeFault::Invalid)
        ));
        let mut duplicate = br#"{"schema":1,"#.to_vec();
        duplicate.extend_from_slice(&serde_json::to_vec(&v).unwrap()[1..]);
        assert!(matches!(
            parse_payload(&duplicate),
            Err(OwnerIntakeFault::Invalid)
        ));
    }

    #[test]
    fn requires_delivered_preview_and_one_apply() {
        let mut s = OwnerEditConnection::new(read(&good()).ok().unwrap());
        assert!(!s.consume_apply());
        assert!(s.claim_for_request().is_some());
        assert!(s.preview_delivery() && s.allows_apply() && s.consume_apply());
        assert!(s.claim_for_request().is_none());
        assert!(!s.preview_delivery());
        assert!(!s.consume_apply());
        let mut expired = OwnerEditConnection::new(read(&good()).ok().unwrap());
        expired.expires = Instant::now();
        assert!(!expired.preview_delivery());
        assert!(!expired.consume_apply());
    }

    #[test]
    fn refuses_path_escape_or_broader_route_and_malformed_digests() {
        for (k, value) in [
            ("workspace", json!("example/work")),
            ("relPath", json!("../README.md")),
            ("relPath", json!("dir/README.md")),
            ("relPath", json!(".env.txt")),
            ("relPath", json!("script.sh")),
            ("direction", json!("auto")),
            ("afterSha256", json!("A".repeat(64))),
            ("afterSha256", json!("3".repeat(64))),
            ("trackedBlobSha1", json!("2".repeat(64))),
            ("extra", json!("scope-all")),
        ] {
            let mut v = good();
            v[k] = value;
            assert!(matches!(read(&v), Err(OwnerIntakeFault::Invalid)), "{k}");
        }
    }
}
