//! The single measured Electron Main generation, not a public listener.
//! The launcher creates both servers. It measures the inherited inbound
//! client and binds Electron's non-inherited reply to the same live process.
//! Never reconnect or use a PID, pipe name, or path supplied by Main.
use super::{
    Child, PinnedImage,
    clipboard::{ClipboardChallenge, REQUEST_BYTES, checked_request, read_frame, run_clipboard},
    overlapped, refused, verify_pipe_endpoint,
};
#[cfg(not(feature = "native-portable-main"))]
use super::{PIPE_BYTES, owned, wide};
use serde::Deserialize;
#[cfg(not(feature = "portable-clipboard-turn"))]
use std::io::Write;
use std::{
    cell::Cell,
    fs::File,
    io,
    os::windows::io::{AsRawHandle, OwnedHandle},
    path::Path,
    ptr::null_mut,
    time::{Duration, Instant},
};
#[cfg(not(feature = "native-portable-main"))]
use std::{ffi::OsStr, ptr::null};
#[cfg(not(feature = "native-portable-main"))]
use windows_sys::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_INVALID_HANDLE, ERROR_IO_PENDING,
        ERROR_NO_DATA, ERROR_PIPE_NOT_CONNECTED,
    },
    Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_INBOUND,
    },
    System::Pipes::{
        CreateNamedPipeW, GetNamedPipeClientProcessId, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
        PIPE_WAIT,
    },
};
use windows_sys::Win32::{
    Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        Pipes::{DisconnectNamedPipe, PeekNamedPipe},
        Threading::{GetProcessId, WaitForSingleObject},
    },
};
use zeroize::Zeroizing;

const CONTROL_BYTES: usize = 512;
const CLAIM_TIME: Duration = Duration::from_secs(30);
const INPUT_TIME: Duration = Duration::from_secs(3);
const DELIVERY_TIME: Duration = Duration::from_secs(2);

// Diagnostic stages carry no request, identity, payload, OS error or path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::windows) enum ClipboardRefusalStage {
    ClaimStartup,
    #[cfg(not(feature = "native-portable-main"))]
    ClaimPipeConnect,
    #[cfg(not(feature = "native-portable-main"))]
    ClaimPipePeer,
    #[cfg(not(feature = "native-portable-main"))]
    ClaimPipeProbe(ClaimProbeRefusal),
    ClaimFrame,
    ClaimProfileSelection,
    ClaimDecodeEncoding,
    ClaimDecodePrefix,
    ClaimDecodeSyntax,
    ClaimDecodeSchema,
    ClaimDecodeProtocol,
    ClaimDecodeDigest,
    ClaimProfileMismatch,
    ClaimAck,
    #[cfg(not(feature = "portable-clipboard-turn"))]
    TurnPackage,
    TurnFrame,
    WorkerLaunch,
    WorkerCustody,
    WorkerResume,
    WorkerFirstFrame,
    OwnerRecheck,
    OwnerStarted,
    WorkerPrecheck,
    WorkerEffect,
    WorkerDrain,
    MainDelivery,
}

impl ClipboardRefusalStage {
    pub(in crate::windows) fn record(self) {
        #[cfg(feature = "portable-clipboard-turn")]
        let _ = self;
        #[cfg(not(feature = "portable-clipboard-turn"))]
        if std::env::var_os("REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH").as_deref()
            == Some(std::ffi::OsStr::new("1"))
        {
            let phase = match self {
                Self::ClaimStartup => "claim-startup",
                Self::ClaimPipeConnect => "claim-pipe-connect",
                Self::ClaimPipePeer => "claim-pipe-peer",
                Self::ClaimPipeProbe(phase) => phase.selector(),
                Self::ClaimFrame => "claim-frame",
                Self::ClaimProfileSelection => "claim-profile-selection",
                Self::ClaimDecodeEncoding => "claim-decode-encoding",
                Self::ClaimDecodePrefix => "claim-decode-prefix",
                Self::ClaimDecodeSyntax => "claim-decode-syntax",
                Self::ClaimDecodeSchema => "claim-decode-schema",
                Self::ClaimDecodeProtocol => "claim-decode-protocol",
                Self::ClaimDecodeDigest => "claim-decode-digest",
                Self::ClaimProfileMismatch => "claim-profile-mismatch",
                Self::ClaimAck => "claim-ack",
                Self::TurnPackage => "turn-package",
                Self::TurnFrame => "turn-frame",
                Self::WorkerLaunch => "worker-launch",
                Self::WorkerCustody => "worker-custody",
                Self::WorkerResume => "worker-resume",
                Self::WorkerFirstFrame => "worker-first-frame",
                Self::OwnerRecheck => "owner-recheck",
                Self::OwnerStarted => "owner-started",
                Self::WorkerPrecheck => "worker-precheck",
                Self::WorkerEffect => "worker-effect",
                Self::WorkerDrain => "worker-drain",
                Self::MainDelivery => "main-delivery",
            };
            let mut stderr = io::stderr().lock();
            if let Self::ClaimPipeProbe(ClaimProbeRefusal::PipeState(at, failure, elapsed)) = self {
                if let Some(elapsed) = elapsed {
                    let _ = writeln!(
                        stderr,
                        concat!(
                            "REL_AI_ACCEPTANCE_CLIPBOARD_REFUSAL={} pipe_peek={} pipe_error={}",
                            " pre_gate_ms={} post_gate_ms={} since_ready_ms={} post_checks={}"
                        ),
                        phase,
                        at.marker(),
                        failure.marker(),
                        elapsed.pre_gate_ms,
                        elapsed.post_gate_ms,
                        elapsed.since_ready_ms,
                        elapsed.post_checks,
                    );
                } else {
                    let _ = writeln!(
                        stderr,
                        "REL_AI_ACCEPTANCE_CLIPBOARD_REFUSAL={phase} pipe_peek={} pipe_error={}",
                        at.marker(),
                        failure.marker(),
                    );
                }
            } else {
                let _ = writeln!(stderr, "REL_AI_ACCEPTANCE_CLIPBOARD_REFUSAL={phase}");
            }
        }
    }
}

#[cfg(not(feature = "native-portable-main"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::windows) enum ClaimProbeRefusal {
    PipeState(ProbePeek, ProbePeekFailure, Option<ClaimConnectElapsed>),
    EarlyBytes,
    AcceptWrite,
    Read,
    Shape,
    ExtraBytes,
    EchoWrite,
    MainIdentity,
    Deadline,
    PackageIdentity,
    PeerIdentity,
}

#[cfg(all(
    not(feature = "native-portable-main"),
    not(feature = "portable-clipboard-turn")
))]
impl ClaimProbeRefusal {
    fn selector(self) -> &'static str {
        match self {
            Self::PipeState(..) => "claim-pipe-probe-pipe-state",
            Self::EarlyBytes => "claim-pipe-probe-early-bytes",
            Self::AcceptWrite => "claim-pipe-probe-accept-write",
            Self::Read => "claim-pipe-probe-read",
            Self::Shape => "claim-pipe-probe-shape",
            Self::ExtraBytes => "claim-pipe-probe-extra-bytes",
            Self::EchoWrite => "claim-pipe-probe-echo-write",
            Self::MainIdentity => "claim-pipe-probe-main",
            Self::Deadline => "claim-pipe-probe-deadline",
            Self::PackageIdentity => "claim-pipe-probe-package",
            Self::PeerIdentity => "claim-pipe-probe-peer",
        }
    }
}

#[cfg(not(feature = "native-portable-main"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::windows) enum ProbePeek {
    AfterPeer,
    BeforeAccept,
    BeforeEcho,
}

#[cfg(not(feature = "native-portable-main"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::windows) enum ProbePeekFailure {
    BrokenPipe,
    NotConnected,
    NoData,
    AccessDenied,
    InvalidHandle,
    IoPending,
    Other,
}

#[cfg(not(feature = "native-portable-main"))]
impl ProbePeekFailure {
    fn from_last_error() -> Self {
        // Sample the failing PeekNamedPipe's last error on this thread.
        // Never construct a second pipe observation or retain raw OS text.
        match io::Error::last_os_error().raw_os_error().map(|e| e as u32) {
            Some(ERROR_BROKEN_PIPE) => Self::BrokenPipe,
            Some(ERROR_PIPE_NOT_CONNECTED) => Self::NotConnected,
            Some(ERROR_NO_DATA) => Self::NoData,
            Some(ERROR_ACCESS_DENIED) => Self::AccessDenied,
            Some(ERROR_INVALID_HANDLE) => Self::InvalidHandle,
            Some(ERROR_IO_PENDING) => Self::IoPending,
            _ => Self::Other,
        }
    }
}

#[cfg(all(
    not(feature = "native-portable-main"),
    not(feature = "portable-clipboard-turn")
))]
impl ProbePeek {
    fn marker(self) -> &'static str {
        match self {
            Self::AfterPeer => "after-peer",
            Self::BeforeAccept => "before-accept",
            Self::BeforeEcho => "before-echo",
        }
    }
}

#[cfg(all(
    not(feature = "native-portable-main"),
    not(feature = "portable-clipboard-turn")
))]
impl ProbePeekFailure {
    fn marker(self) -> &'static str {
        match self {
            Self::BrokenPipe => "broken-pipe",
            Self::NotConnected => "not-connected",
            Self::NoData => "no-data",
            Self::AccessDenied => "access-denied",
            Self::InvalidHandle => "invalid-handle",
            Self::IoPending => "io-pending",
            Self::Other => "other",
        }
    }
}

#[cfg(not(feature = "native-portable-main"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::windows) struct ClaimConnectElapsed {
    pre_gate_ms: u16,
    post_gate_ms: u16,
    since_ready_ms: u16,
    post_checks: u8,
}

#[cfg(not(feature = "native-portable-main"))]
#[derive(Default)]
struct ClaimConnectTiming {
    seen_ready: Cell<Option<Instant>>,
    last_pre_gate: Cell<Duration>,
    post_gate: Cell<Duration>,
    post_checks: Cell<u8>,
}

#[cfg(not(feature = "native-portable-main"))]
impl ClaimConnectTiming {
    fn add_gate(&self, duration: Duration) {
        if self.seen_ready.get().is_some() {
            self.post_gate
                .set(self.post_gate.get().saturating_add(duration));
            self.post_checks
                .set(self.post_checks.get().saturating_add(1));
        } else {
            // Only the last gate may have overlapped the client's open.
            self.last_pre_gate.set(duration);
        }
    }

    fn elapsed(&self, now: Instant) -> Option<ClaimConnectElapsed> {
        let since_ready = now.saturating_duration_since(self.seen_ready.get()?);
        let post_checks = self.post_checks.get();
        if !(1..=3).contains(&post_checks) {
            return None;
        }
        let ms = |duration: Duration| duration.min(CLAIM_TIME).as_millis() as u16;
        Some(ClaimConnectElapsed {
            pre_gate_ms: ms(self.last_pre_gate.get()),
            post_gate_ms: ms(self.post_gate.get().min(since_ready)),
            since_ready_ms: ms(since_ready),
            post_checks,
        })
    }
}

#[cfg(not(feature = "native-portable-main"))]
fn observe_stock_connect_latency() -> bool {
    !cfg!(feature = "portable-clipboard-turn")
        && [
            ("REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH", "1"),
            ("REL_AI_RELEASE_INSTALL_TEST", "1"),
            ("REL_AI_INSTALLER_TEST_ISOLATED", "1"),
            ("REL_AI_ALLOW_PRODUCTION_INSTALLER_TEST", "1"),
            ("GITHUB_ACTIONS", "true"),
            ("RUNNER_ENVIRONMENT", "github-hosted"),
            ("GITHUB_REF", "refs/heads/rust-port"),
            ("GITHUB_REPOSITORY", "Kyne0328/rel-ai-chatgpt-web-harness"),
        ]
        .iter()
        .all(|(key, value)| std::env::var_os(key).as_deref() == Some(std::ffi::OsStr::new(value)))
}

#[cfg(not(feature = "native-portable-main"))]
pub(super) struct ElectronClaimPipe {
    read: File,
    id: String,
}

#[cfg(not(feature = "native-portable-main"))]
impl ElectronClaimPipe {
    pub(super) fn listen(id: String) -> io::Result<Self> {
        let name = wide(OsStr::new(&format!(r"\\.\pipe\RelAiDesktop-{id}-claim")))?;
        // One overlapped, byte-mode, read-only instance. Null security
        // attributes also make the server handle non-inheritable.
        let server = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                PIPE_BYTES,
                PIPE_BYTES,
                0,
                null(),
            )
        };
        Ok(Self {
            read: File::from(owned(server)?),
            id,
        })
    }

    fn verify_peer(&self, expected_pid: u32) -> io::Result<()> {
        let mut actual = 0;
        // SAFETY: ask the kernel about this held connection, not the name,
        // nonce or a PID from an untrusted frame. Never accept another client.
        if expected_pid == 0
            || unsafe { GetNamedPipeClientProcessId(self.read.as_raw_handle(), &mut actual) } == 0
            || actual != expected_pid
        {
            return Err(refused());
        }
        Ok(())
    }

    fn offer(&self, role: &str, pid: u32) -> String {
        format!(
            "{{\"version\":1,\"installedBootstrap\":{{\"role\":\"{role}\",\"electronPid\":{pid},\"claimPipe\":\"{}\"}}}}\n",
            self.id,
        )
    }

    fn accept(
        &self,
        expected_pid: u32,
        check: &dyn Fn() -> io::Result<()>,
        timing: Option<&ClaimConnectTiming>,
    ) -> Result<(), ClipboardRefusalStage> {
        let checked = || {
            if let Some(timing) = timing {
                let start = Instant::now();
                let result = check();
                timing.add_gate(start.elapsed());
                result
            } else {
                check()
            }
        };
        overlapped::connect(&self.read, &checked, timing.map(|probe| &probe.seen_ready))
            .map_err(|_| ClipboardRefusalStage::ClaimPipeConnect)?;
        self.verify_peer(expected_pid)
            .map_err(|_| ClipboardRefusalStage::ClaimPipePeer)?;
        self.require_empty(ProbePeek::AfterPeer, ClaimProbeRefusal::EarlyBytes)
            .map_err(|stage| match stage {
                ClipboardRefusalStage::ClaimPipeProbe(ClaimProbeRefusal::PipeState(
                    at @ ProbePeek::AfterPeer,
                    error @ ProbePeekFailure::BrokenPipe,
                    _,
                )) => ClipboardRefusalStage::ClaimPipeProbe(ClaimProbeRefusal::PipeState(
                    at,
                    error,
                    timing.and_then(|sample| sample.elapsed(Instant::now())),
                )),
                other => other,
            })
    }

    fn require_empty(
        &self,
        at: ProbePeek,
        nonempty: ClaimProbeRefusal,
    ) -> Result<(), ClipboardRefusalStage> {
        use ClipboardRefusalStage::ClaimPipeProbe;
        match peek_available(&self.read, ProbePeekFailure::from_last_error) {
            Ok(0) => Ok(()),
            Ok(_) => Err(ClaimPipeProbe(nonempty)),
            Err(failure) => Err(ClaimPipeProbe(ClaimProbeRefusal::PipeState(
                at, failure, None,
            ))),
        }
    }

    fn bind(
        &self,
        input: &File,
        expected_pid: u32,
        check: &dyn Fn() -> Result<(), ClaimProbeRefusal>,
    ) -> Result<(), ClipboardRefusalStage> {
        use ClaimProbeRefusal::*;
        use ClipboardRefusalStage::ClaimPipeProbe;
        // Do not authorize any client write until the kernel confirms the
        // original Main. Only the attested inbound can convey acceptance.
        let timing = observe_stock_connect_latency().then(ClaimConnectTiming::default);
        self.accept(
            expected_pid,
            &|| check().map_err(|_| refused()),
            timing.as_ref(),
        )?;
        let first_rejection = Cell::new(None);
        let verify =
            || check().and_then(|()| self.verify_peer(expected_pid).map_err(|_| PeerIdentity));
        let attached = || {
            verify().map_err(|reason| {
                // Keep the exact failing predicate in the I/O callback.
                // Do not resample a deadline or the live owner on error.
                if first_rejection.get().is_none() {
                    first_rejection.set(Some(reason));
                }
                refused()
            })
        };
        let phase = |fallback| ClaimPipeProbe(first_rejection.get().unwrap_or(fallback));

        verify().map_err(ClaimPipeProbe)?;
        self.require_empty(ProbePeek::BeforeAccept, EarlyBytes)?;
        overlapped::write(input, b"claim-pipe accepted\n", &attached)
            .map_err(|_| phase(AcceptWrite))?;
        let probe = read_frame(&self.read, PROBE_BYTES, &attached).map_err(|_| phase(Read))?;
        let echo = claim_pipe_echo(&probe).map_err(|_| ClaimPipeProbe(Shape))?;
        verify().map_err(ClaimPipeProbe)?;
        self.require_empty(ProbePeek::BeforeEcho, ExtraBytes)?;
        overlapped::write(input, &echo, &attached).map_err(|_| phase(EchoWrite))
    }
}

#[cfg(not(feature = "native-portable-main"))]
const CLAIM_PIPE_PROBE: &[u8] = b"claim-pipe probe ";
#[cfg(not(feature = "native-portable-main"))]
const PROBE_BYTES: usize = CLAIM_PIPE_PROBE.len() + 32 + 1;

#[cfg(not(feature = "native-portable-main"))]
fn claim_pipe_echo(bytes: &[u8]) -> io::Result<Vec<u8>> {
    let nonce = bytes
        .strip_prefix(CLAIM_PIPE_PROBE)
        .and_then(|tail| tail.strip_suffix(b"\n"))
        .filter(|nonce| {
            nonce.len() == 32
                && nonce
                    .iter()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
        })
        .ok_or_else(refused)?;
    Ok([b"claim-pipe bound ".as_slice(), nonce, b"\n"].concat())
}

pub(super) struct MainGeneration {
    input: OwnedHandle,
    #[cfg(feature = "native-portable-main")]
    output: OwnedHandle,
    #[cfg(not(feature = "native-portable-main"))]
    output: ElectronClaimPipe,
}

impl MainGeneration {
    pub(super) fn retain(
        input: OwnedHandle,
        #[cfg(feature = "native-portable-main")] output: OwnedHandle,
        #[cfg(not(feature = "native-portable-main"))] output: ElectronClaimPipe,
    ) -> io::Result<Self> {
        // Preserve witnesses after CreateProcess, never as inheritable ends
        // of the worker or any later process spawned by this launcher.
        #[cfg(feature = "native-portable-main")]
        let handles = [&input, &output];
        #[cfg(not(feature = "native-portable-main"))]
        let handles = [&input];
        for handle in handles {
            if unsafe { SetHandleInformation(handle.as_raw_handle(), HANDLE_FLAG_INHERIT, 0) } == 0
            {
                return Err(refused());
            }
        }
        Ok(Self { input, output })
    }

    fn verify(&self, child: &Child) -> io::Result<()> {
        let process = child.process.as_raw_handle();
        // Refer to the original retained process and exact inherited input.
        // The ordinary reply is independently bound to this live process.
        if child.thread.is_some()
            || unsafe {
                GetProcessId(process) != child.child_id
                    || WaitForSingleObject(process, 0) != WAIT_TIMEOUT
            }
        {
            return Err(refused());
        }
        verify_pipe_endpoint(&child.process, self.input.as_raw_handle(), &self.input)?;
        #[cfg(feature = "native-portable-main")]
        verify_pipe_endpoint(&child.process, self.output.as_raw_handle(), &self.output)?;
        Ok(())
    }
}

struct DispatchObservation {
    binding: &'static str,
    request_id: String,
    pid: u32,
}

/// Only bounded observer data crosses the per-turn pin fence. This result
/// cannot retain a PE handle, borrowed result, or Clipboard bytes.
pub(in crate::windows) struct RetiredMainTurn {
    keep_generation: bool,
    observation: Option<DispatchObservation>,
}

impl RetiredMainTurn {
    #[cfg(not(feature = "portable-clipboard-turn"))]
    pub(in crate::windows) fn has_dispatch(&self) -> bool {
        self.observation.is_some()
    }

    pub(in crate::windows) fn publish_after_unpin(
        self,
        #[cfg(feature = "portable-clipboard-turn")]
        observer: &mut crate::windows::extraction::Observer,
    ) -> bool {
        if let Some(observation) = self.observation
            && std::env::var_os("REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH").as_deref()
                == Some(std::ffi::OsStr::new("1"))
        {
            // Observation only. The original launcher owns this sink and
            // the exact child/Job/ACK witness. Captured role evidence never
            // carries paths, profile hashes, Clipboard bytes, or child text.
            let frame = serde_json::json!({
                "productionDispatch": {
                    "entrypoint": "installed-production-default",
                    "method": "tools/call",
                    "transport": "streamable-http",
                    "routedBinding": observation.binding,
                    "handler": "rust",
                    "implementationCrate": "relai-mcp",
                    "usedLegacyFallback": false,
                    "correlation": observation.request_id,
                },
                "childPid": observation.pid,
            });
            #[cfg(feature = "portable-clipboard-turn")]
            observer.emit(format!("REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH={frame}\n").as_bytes());
            #[cfg(not(feature = "portable-clipboard-turn"))]
            let _ = writeln!(
                io::stderr().lock(),
                "REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH={frame}"
            );
        }
        self.keep_generation
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Claim<'a> {
    phase: &'a str,
    version: u8,
    profile_sha256: &'a str,
}

fn check_claim(bytes: &[u8], profile: &str) -> Result<(), ClipboardRefusalStage> {
    let claim = serde_json::from_slice::<Claim<'_>>(bytes).map_err(|error| {
        // Classify only an already rejected line. Never publish the Serde
        // error, frame bytes, digest, path, or any field names from the wire.
        if std::str::from_utf8(bytes).is_err() {
            ClipboardRefusalStage::ClaimDecodeEncoding
        } else if !matches!(
            bytes
                .iter()
                .copied()
                .find(|byte| !matches!(byte, b' ' | b'\t' | b'\r' | b'\n')),
            Some(b'{' | b'[')
        ) {
            ClipboardRefusalStage::ClaimDecodePrefix
        } else if error.is_data() {
            ClipboardRefusalStage::ClaimDecodeSchema
        } else {
            ClipboardRefusalStage::ClaimDecodeSyntax
        }
    })?;
    if claim.phase != "claim" || claim.version != 1 {
        return Err(ClipboardRefusalStage::ClaimDecodeProtocol);
    }
    if claim.profile_sha256.len() != 64
        || !claim
            .profile_sha256
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(ClipboardRefusalStage::ClaimDecodeDigest);
    }
    if claim.profile_sha256 != profile {
        return Err(ClipboardRefusalStage::ClaimProfileMismatch);
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChallengeReply<'a> {
    phase: &'a str,
    request_id: &'a str,
    ok: bool,
}

fn matches_reply(bytes: &[u8], phase: &str, request_id: &str) -> bool {
    serde_json::from_slice::<ChallengeReply<'_>>(bytes)
        .is_ok_and(|reply| reply.phase == phase && reply.request_id == request_id && reply.ok)
}

fn available(file: &File) -> io::Result<u32> {
    peek_available(file, refused)
}

fn peek_available<E>(file: &File, on_failure: impl FnOnce() -> E) -> Result<u32, E> {
    let mut bytes = 0;
    if unsafe {
        PeekNamedPipe(
            file.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            &mut bytes,
            null_mut(),
        )
    } == 0
    {
        return Err(on_failure());
    }
    Ok(bytes)
}

impl Child {
    #[cfg(feature = "native-portable-main")]
    fn main_output(&self) -> io::Result<&File> {
        self.stdout.as_ref().ok_or_else(refused)
    }

    #[cfg(not(feature = "native-portable-main"))]
    fn electron_claim_pipe(&self) -> io::Result<&ElectronClaimPipe> {
        self.main_generation
            .as_ref()
            .map(|generation| &generation.output)
            .ok_or_else(refused)
    }

    #[cfg(not(feature = "native-portable-main"))]
    fn main_output(&self) -> io::Result<&File> {
        Ok(&self.electron_claim_pipe()?.read)
    }

    fn verify_control_main(&self) -> io::Result<()> {
        self.verify_original_main()?;
        #[cfg(not(feature = "native-portable-main"))]
        self.electron_claim_pipe()?.verify_peer(self.child_id)?;
        Ok(())
    }

    fn verify_original_main(&self) -> io::Result<()> {
        self.main_generation
            .as_ref()
            .ok_or_else(refused)?
            .verify(self)
    }

    pub(in crate::windows) fn verify_running_main(&self, image: &PinnedImage) -> io::Result<()> {
        self.verify_original_main()?;
        image
            .reconcile(&self.process)
            .map_err(|error| error.into_io())
    }

    pub(in crate::windows) fn claim_main(
        &self,
        profile_sha: Option<&str>,
        #[cfg(feature = "native-portable-main")] successor: Option<&str>,
        current_package: &dyn Fn() -> bool,
    ) -> io::Result<()> {
        let deadline = Instant::now() + CLAIM_TIME;
        #[cfg(not(feature = "native-portable-main"))]
        let claim_gate = || {
            self.verify_original_main()
                .map_err(|_| ClaimProbeRefusal::MainIdentity)?;
            if Instant::now() >= deadline {
                return Err(ClaimProbeRefusal::Deadline);
            }
            // The existing package callback remains opaque here. Its
            // rejection is distinct from the preceding handle/deadline checks.
            current_package()
                .then_some(())
                .ok_or(ClaimProbeRefusal::PackageIdentity)
        };
        #[cfg(not(feature = "native-portable-main"))]
        let check = || claim_gate().map_err(|_| refused());
        #[cfg(feature = "native-portable-main")]
        let check = || {
            self.verify_original_main()?;
            (Instant::now() < deadline && current_package())
                .then_some(())
                .ok_or_else(refused)
        };
        // The offer has no authority. Main first attests inherited stdin
        // with the measured backend, and this launcher keeps its package
        // and original process witnesses pinned through the claim.
        #[cfg(feature = "native-portable-main")]
        let role = "windows-portable-native";
        #[cfg(all(
            feature = "portable-clipboard-turn",
            not(feature = "native-portable-main")
        ))]
        let role = crate::portable::ROLE;
        #[cfg(not(feature = "portable-clipboard-turn"))]
        let role = "windows-installed-electron";
        #[cfg(not(feature = "native-portable-main"))]
        let startup = self.electron_claim_pipe()?.offer(role, self.child_id);
        #[cfg(feature = "native-portable-main")]
        let startup = format!(
            "{{\"version\":1,\"installedBootstrap\":{{\"role\":\"{role}\",\"nativePid\":{},\"restartEpoch\":{}}}}}\n",
            self.child_id,
            serde_json::to_string(&successor).map_err(|_| refused())?,
        );
        overlapped::write(&self.stdin, startup.as_bytes(), &check)
            .inspect_err(|_| ClipboardRefusalStage::ClaimStartup.record())?;
        let profile_sha = profile_sha.ok_or_else(|| {
            ClipboardRefusalStage::ClaimProfileSelection.record();
            refused()
        })?;
        let attached = || {
            check()?;
            #[cfg(not(feature = "native-portable-main"))]
            self.electron_claim_pipe()?.verify_peer(self.child_id)?;
            Ok(())
        };
        #[cfg(not(feature = "native-portable-main"))]
        self.electron_claim_pipe()?
            .bind(&self.stdin, self.child_id, &claim_gate)
            .map_err(|stage| {
                stage.record();
                refused()
            })?;
        let claim = read_frame(self.main_output()?, CONTROL_BYTES, &attached)
            .inspect_err(|_| ClipboardRefusalStage::ClaimFrame.record())?;
        check_claim(&claim, profile_sha).map_err(|stage| {
            stage.record();
            refused()
        })?;
        attached().inspect_err(|_| ClipboardRefusalStage::ClaimAck.record())?;
        overlapped::write(
            &self.stdin,
            b"{\"phase\":\"claimed\",\"version\":1}\n",
            &attached,
        )
        .inspect_err(|_| ClipboardRefusalStage::ClaimAck.record())
    }

    #[cfg(feature = "native-portable-main")]
    pub(in crate::windows) fn accept_native_restart(
        &self,
        current: &dyn Fn() -> bool,
        epoch: impl Fn() -> Option<String>,
    ) -> io::Result<String> {
        let deadline = Instant::now() + INPUT_TIME;
        let check = || {
            self.verify_original_main()?;
            (current() && Instant::now() < deadline)
                .then_some(())
                .ok_or_else(refused)
        };
        let output = self.main_output()?;
        let request = read_frame(output, CONTROL_BYTES, &check)?;
        let owned_epoch = epoch().ok_or_else(refused)?;
        if request.as_slice() != format!("restart {owned_epoch}\n").as_bytes()
            || available(output)? != 0
        {
            return Err(refused());
        }
        overlapped::write(&self.stdin, b"restart accepted\n", &|| {
            check()?;
            (epoch().as_deref() == Some(owned_epoch.as_str()) && available(output)? == 0)
                .then_some(())
                .ok_or_else(refused)
        })?;
        Ok(owned_epoch)
    }

    pub(in crate::windows) fn wait_main_input(&self) -> io::Result<bool> {
        let input = self.main_output()?;
        loop {
            match unsafe { WaitForSingleObject(self.process.as_raw_handle(), 50) } {
                WAIT_OBJECT_0 => return Ok(false),
                WAIT_TIMEOUT => {}
                _ => return Err(refused()),
            }
            if available(input)? != 0 {
                self.verify_control_main()?;
                return Ok(true);
            }
        }
    }

    pub(in crate::windows) fn relay_main_clipboard(
        &self,
        root: &Path,
        image: &PinnedImage,
        current_package: &dyn Fn() -> bool,
        previous_request: &mut Option<String>,
        #[cfg(not(feature = "portable-clipboard-turn"))] stage: &Cell<ClipboardRefusalStage>,
        #[cfg(feature = "portable-clipboard-turn")] closing: &mut Option<crate::portable::Intent>,
    ) -> io::Result<RetiredMainTurn> {
        #[cfg(feature = "portable-clipboard-turn")]
        let stage = &Cell::new(ClipboardRefusalStage::TurnFrame);
        stage.set(ClipboardRefusalStage::TurnFrame);
        let initial_deadline = Instant::now() + INPUT_TIME;
        let input = self.main_output()?;
        let check = || {
            self.verify_control_main()?;
            if !current_package() {
                return Err(refused());
            }
            Ok(())
        };
        let initial = read_frame(input, REQUEST_BYTES, &|| {
            check()?;
            (Instant::now() < initial_deadline)
                .then_some(())
                .ok_or_else(refused)
        })?;
        #[cfg(feature = "portable-clipboard-turn")]
        if let Some((intent, acknowledgement)) = crate::portable::Intent::decode(&initial) {
            // Entry is reachable only after a live profile claim and every
            // prior Clipboard turn's exact delivery ACK and Job retirement.
            // One terminal control on the original stream; no new requests.
            let deadline = Instant::now() + DELIVERY_TIME;
            let ready_to_acknowledge = || {
                check()?;
                (Instant::now() < deadline && available(input)? == 0)
                    .then_some(())
                    .ok_or_else(refused)
            };
            #[cfg(feature = "native-portable-main")]
            overlapped::write(
                &self.stdin,
                acknowledgement.as_bytes(),
                &ready_to_acknowledge,
            )?;
            #[cfg(not(feature = "native-portable-main"))]
            overlapped::write_terminal_ack(
                &self.stdin,
                acknowledgement.as_bytes(),
                deadline,
                &ready_to_acknowledge,
            )?;
            *closing = Some(intent);
            return Ok(RetiredMainTurn {
                keep_generation: false,
                observation: None,
            });
        }
        let (request_id, binding) = checked_request(&initial)?;
        if previous_request.as_ref() == Some(&request_id) {
            return Err(refused());
        }
        // The original Main owns request minting and cannot rebind or replay
        // a Utility lease. Retain the last ID to reject immediate duplicates
        // as well; there is no automatic rerun path in this broker.
        *previous_request = Some(request_id.clone());

        let expecting = Cell::new(false);
        let revoked = Cell::new(false);
        let current = || {
            // Input is legal only for a live, outstanding challenge. Any
            // other bytes (including cancellation) irrevocably end this turn.
            if revoked.get()
                || check().is_err()
                || (!expecting.get() && !available(input).is_ok_and(|bytes| bytes == 0))
            {
                revoked.set(true);
                return false;
            }
            true
        };
        let mut challenge = |kind, matched: &str, deadline| {
            if matched != request_id || !current() {
                return Err(refused());
            }
            let name = match kind {
                ClipboardChallenge::Recheck => "recheck",
                ClipboardChallenge::Started => "started",
            };
            let check_challenge = || {
                (current() && Instant::now() < deadline)
                    .then_some(())
                    .ok_or_else(refused)
            };
            let event = format!("{{\"phase\":\"{name}\",\"requestId\":\"{request_id}\"}}\n");
            expecting.set(true);
            let responded = (|| {
                overlapped::write(&self.stdin, event.as_bytes(), &check_challenge)?;
                let bytes = read_frame(input, CONTROL_BYTES, &check_challenge)?;
                if !matches_reply(&bytes, name, &request_id) {
                    return Err(refused());
                }
                Ok(())
            })();
            expecting.set(false);
            responded?;
            check_challenge()
        };
        let turn = run_clipboard(image, root, &initial, &current, &mut challenge, stage)?;
        if !current() {
            // Never disclose output after original lease/endpoint loss. Job
            // stop/retirement already ran; Main observes irreversible EOF.
            return Err(refused());
        }

        #[derive(Deserialize)]
        struct Status<'a> {
            ok: bool,
            error: Option<&'a str>,
        }
        let status = turn
            .terminal
            .as_deref()
            .and_then(|bytes| serde_json::from_slice::<Status<'_>>(bytes).ok());
        let known = status
            .as_ref()
            .is_some_and(|status| status.error != Some("CLIPBOARD_WRITE_OUTCOME_UNKNOWN"));

        let mut output = Zeroizing::new(format!(
            "{{\"phase\":\"retired\",\"requestId\":\"{request_id}\",\"retired\":{},\"terminal\":",
            turn.retired,
        ).into_bytes());
        if let Some(terminal) = &turn.terminal {
            output.extend_from_slice(terminal.strip_suffix(b"\n").ok_or_else(refused)?);
        } else {
            output.extend_from_slice(b"null");
        }
        if turn.retired && known {
            let pid = turn.worker_pid.ok_or_else(refused)?;
            let sha256 = image.measured_sha256()?;
            // The separately extracted release verifier compares this real
            // held process/image witness to the exact packaged backend.
            output.extend_from_slice(
                format!(",\"worker\":{{\"pid\":{pid},\"sha256\":\"{sha256}\"}}",).as_bytes(),
            );
        }
        output.extend_from_slice(b"}\n");

        if turn.retired && status.as_ref().is_some_and(|status| status.ok) {
            stage.set(ClipboardRefusalStage::MainDelivery);
        }
        let deadline = Instant::now() + DELIVERY_TIME;
        // Main can acknowledge after reading the last byte even before the
        // final WriteFile completion reaches us. Only the exact fixed ACK
        // is consumed; do not overread a subsequently authorized request.
        expecting.set(true);
        let delivering = || {
            (current() && Instant::now() < deadline)
                .then_some(())
                .ok_or_else(refused)
        };
        overlapped::write(&self.stdin, &output, &delivering)?;
        let receipt = format!("{{\"phase\":\"received\",\"requestId\":\"{request_id}\"}}\n");
        let mut remaining = receipt.as_bytes();
        let mut returned = [0; CONTROL_BYTES];
        while !remaining.is_empty() {
            let n = overlapped::read(input, &mut returned[..remaining.len()], &delivering)?;
            if returned[..n] != remaining[..n] {
                return Err(refused());
            }
            remaining = &remaining[n..];
        }
        delivering()?;
        let observation = turn
            .worker_pid
            .filter(|_| turn.retired && status.is_some_and(|status| status.ok))
            .map(|pid| DispatchObservation {
                binding,
                request_id,
                pid,
            });
        // A retired turn with no trusted outcome closes the immutable
        // generation. A child witness does not make a write retry safe.
        Ok(RetiredMainTurn {
            keep_generation: turn.retired && known,
            observation,
        })
    }

    #[cfg(feature = "portable-clipboard-turn")]
    pub(in crate::windows) fn wait_for_portable_exit(mut self) -> io::Result<u32> {
        // Keep both original endpoint witnesses through the signaled process
        // boundary. EOF, a timeout or any queued tail is not a clean exit.
        // SAFETY: this is the process handle returned by our CreateProcessW.
        if unsafe { WaitForSingleObject(self.process.as_raw_handle(), 10_000) } != WAIT_OBJECT_0 {
            self.close_main_carrier();
            self.wait()?;
            return Err(refused());
        }
        #[cfg(feature = "native-portable-main")]
        if available(self.main_output()?)? != 0 {
            return Err(refused());
        }
        // The Electron writer is not inherited. A genuine broken pipe
        // rejects any remaining writer or buffered terminal tail.
        #[cfg(not(feature = "native-portable-main"))]
        super::clipboard::require_broken_pipe(self.main_output()?)?;
        self.wait()
    }

    pub(in crate::windows) fn close_main_carrier(&mut self) {
        self.main_generation.take();
        // The Electron generation's dedicated reply has just closed above;
        // no arbitrary log stream is read or parsed. Native Portable keeps
        // its original stdout lifecycle untouched.
        unsafe { DisconnectNamedPipe(self.stdin.as_raw_handle()) };
        #[cfg(feature = "native-portable-main")]
        if let (Some(output), Ok(process)) = (self.stdout.take(), self.process.try_clone()) {
            let _ = std::thread::Builder::new()
                .name("installed-electron-closed-carrier".into())
                .spawn(move || {
                    let check = || {
                        (unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } == WAIT_TIMEOUT)
                            .then_some(())
                            .ok_or_else(refused)
                    };
                    let mut bytes = Zeroizing::new([0; 4096]);
                    while overlapped::read(&output, &mut bytes[..], &check).is_ok() {}
                });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(feature = "native-portable-main"))]
    #[test]
    fn terminal_ack_commits_only_the_exact_completed_write() -> io::Result<()> {
        let id = super::super::private_nonce()?;
        let frame = b"inert terminal ack\n";
        let deadline = Instant::now() + INPUT_TIME;
        for terminal in [false, true] {
            let (input, inlet) = super::super::electron_main_inlet(&format!(
                r"\\.\pipe\RelAiDesktop-{id}-terminal-{terminal}"
            ))?;
            let checked = Cell::new(false);
            let check = || {
                if checked.replace(true) {
                    Err(refused())
                } else {
                    Ok(())
                }
            };
            // On this fresh pipe the short write fits in the kernel buffer.
            // Simulate loss of the issuer at its next post-delivery check.
            let sent = if terminal {
                overlapped::write_terminal_ack(&input, frame, deadline, &check)
            } else {
                overlapped::write(&input, frame, &check)
            };
            assert_eq!(sent.is_ok(), terminal);
            let mut received = [0; 32];
            let count = overlapped::read(&File::from(inlet), &mut received, &|| {
                (Instant::now() < deadline)
                    .then_some(())
                    .ok_or_else(refused)
            })?;
            assert_eq!(&received[..count], frame);
        }
        let (input, inlet) = super::super::electron_main_inlet(&format!(
            r"\\.\pipe\RelAiDesktop-{id}-terminal-refused"
        ))?;
        assert!(
            overlapped::write_terminal_ack(&input, frame, deadline, &|| Err(refused())).is_err()
        );
        assert!(overlapped::write_terminal_ack(&input, frame, Instant::now(), &|| Ok(())).is_err());
        assert!(overlapped::write_terminal_ack(&input, b"", deadline, &|| Ok(())).is_err());
        assert_eq!(available(&File::from(inlet.try_clone()?))?, 0);
        drop(inlet);
        assert!(overlapped::write_terminal_ack(&input, frame, deadline, &|| Ok(())).is_err());
        Ok(())
    }

    #[cfg(not(feature = "native-portable-main"))]
    #[test]
    fn claim_pipe_has_one_local_known_peer_and_no_preaccepted_bytes() -> io::Result<()> {
        use std::{fs::OpenOptions, io::Write, os::windows::fs::OpenOptionsExt};
        use windows_sys::Win32::Foundation::{GENERIC_WRITE, GetHandleInformation};
        use windows_sys::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;

        for (foreign, early) in [(false, false), (true, false), (false, true)] {
            let id = super::super::private_nonce()?;
            let pipe = ElectronClaimPipe::listen(id.clone())?;
            assert!(
                ElectronClaimPipe::listen(id.clone()).is_err(),
                "not a shared listener"
            );
            let path = format!(r"\\.\pipe\RelAiDesktop-{id}-claim");
            let mut flags = 0;
            assert_ne!(
                unsafe { GetHandleInformation(pipe.read.as_raw_handle(), &mut flags) },
                0
            );
            assert_eq!(flags & HANDLE_FLAG_INHERIT, 0);
            let mut client = OpenOptions::new()
                .write(true)
                .access_mode(GENERIC_WRITE | FILE_READ_ATTRIBUTES)
                .share_mode(0)
                .open(path)?;
            let nonce = "0123456789abcdef0123456789abcdef";
            let probe = format!("claim-pipe probe {nonce}\n");
            if early {
                client.write_all(probe.as_bytes())?;
            }
            let deadline = Instant::now() + INPUT_TIME;
            let check = || {
                (Instant::now() < deadline)
                    .then_some(())
                    .ok_or_else(refused)
            };
            let actual_pid = std::process::id();
            let expected = if foreign { actual_pid ^ 1 } else { actual_pid };
            let expected_result = if foreign {
                Err(ClipboardRefusalStage::ClaimPipePeer)
            } else if early {
                Err(ClipboardRefusalStage::ClaimPipeProbe(
                    ClaimProbeRefusal::EarlyBytes,
                ))
            } else {
                Ok(())
            };
            let latency = ClaimConnectTiming::default();
            assert_eq!(
                pipe.accept(expected, &check, Some(&latency)),
                expected_result
            );
            assert_eq!(
                latency.elapsed(Instant::now()).map(|row| row.post_checks),
                Some(1)
            );
            if !foreign && !early {
                client.write_all(probe.as_bytes())?;
                let frame = read_frame(&pipe.read, PROBE_BYTES, &check)?;
                assert_eq!(
                    claim_pipe_echo(&frame)?,
                    format!("claim-pipe bound {nonce}\n").as_bytes()
                );
                for malformed in [
                    &probe.as_bytes()[..probe.len() - 1],
                    b"claim-pipe probe ABCDEF0123456789abcdef0123456789\n",
                    b"claim-pipe probe x\n",
                    b"{\"phase\":\"claim\"}\n",
                    b"claim-pipe probe 0123456789abcdef0123456789abcdef\nextra",
                ] {
                    assert!(claim_pipe_echo(malformed).is_err());
                }
                drop(client);
                assert_eq!(
                    pipe.require_empty(ProbePeek::BeforeEcho, ClaimProbeRefusal::ExtraBytes),
                    Err(ClipboardRefusalStage::ClaimPipeProbe(
                        ClaimProbeRefusal::PipeState(
                            ProbePeek::BeforeEcho,
                            ProbePeekFailure::BrokenPipe,
                            None,
                        ),
                    )),
                    "the actual retired peer has a fixed Peek failure, not an empty pipe"
                );
                super::super::clipboard::require_broken_pipe(&pipe.read)?;
            }
        }
        let timing = ClaimConnectTiming::default();
        let seen = Instant::now();
        timing.add_gate(Duration::from_millis(5000));
        timing.add_gate(Duration::from_millis(300));
        assert_eq!(timing.elapsed(seen), None);
        timing.seen_ready.set(Some(seen));
        timing.add_gate(Duration::from_millis(2000));
        timing.add_gate(Duration::from_millis(2100));
        assert_eq!(
            timing.elapsed(seen + Duration::from_millis(4300)),
            Some(ClaimConnectElapsed {
                pre_gate_ms: 300,
                post_gate_ms: 4100,
                since_ready_ms: 4300,
                post_checks: 2,
            }),
        );
        assert_first_probe_refusal_without_echo()?;
        assert_electron_inlet_rechecks_during_a_pending_read()
    }

    #[cfg(not(feature = "native-portable-main"))]
    fn assert_electron_inlet_rechecks_during_a_pending_read() -> io::Result<()> {
        use std::{sync::mpsc, thread};

        let id = super::super::private_nonce()?;
        let (input, inlet) =
            super::super::electron_main_inlet(&format!(r"\\.\pipe\RelAiDesktop-{id}-concurrent"))?;
        let reader = File::from(inlet.try_clone()?);
        let launcher = super::super::owned_current_process()?;
        let (pending, ready) = mpsc::sync_channel(1);
        let (verified, release) = mpsc::sync_channel(1);
        let deadline = Instant::now() + INPUT_TIME + INPUT_TIME;
        let before_deadline = || {
            (Instant::now() < deadline)
                .then_some(())
                .ok_or_else(refused)
        };
        thread::scope(|scope| -> io::Result<()> {
            let release_reader = scope.spawn(move || -> io::Result<bool> {
                // The positive test writes only after custody succeeded.
                // On failure unblock the isolated reader for bounded cleanup,
                // so a synchronous-mode regression cannot hang the test.
                let verified_before_byte = release.recv_timeout(INPUT_TIME).is_ok();
                overlapped::write(&input, b"x", &before_deadline)?;
                Ok(verified_before_byte)
            });
            let read = scope.spawn(move || -> io::Result<()> {
                let mut byte = [0];
                let polls = Cell::new(0_u8);
                let count = overlapped::read(&reader, &mut byte, &|| {
                    before_deadline()?;
                    let poll = polls.get();
                    polls.set(poll.saturating_add(1));
                    if poll == 1 {
                        // Before any test byte has been sent, a second
                        // check witnesses a submitted pending native read.
                        let _ = pending.try_send(());
                    }
                    Ok(())
                })?;
                if count != 1 || byte != *b"x" {
                    return Err(io::Error::other(
                        "Inert inlet did not retire its exact read.",
                    ));
                }
                Ok(())
            });
            let custody = ready
                .recv_timeout(INPUT_TIME)
                .map_err(|_| io::Error::other("Inert inlet did not produce a pending read."))
                .and_then(|()| {
                    super::super::verify_pipe_endpoint(&launcher, inlet.as_raw_handle(), &inlet)
                });
            if custody.is_ok() {
                let _ = verified.try_send(());
            }
            drop(verified);
            let verified_before_byte = release_reader.join().map_err(|_| refused())??;
            read.join().map_err(|_| refused())??;
            custody?;
            if !verified_before_byte {
                return Err(io::Error::other(
                    "Inert custody was blocked by a pending inlet read.",
                ));
            }
            Ok(())
        })
    }

    #[cfg(not(feature = "native-portable-main"))]
    fn assert_first_probe_refusal_without_echo() -> io::Result<()> {
        use std::{
            fs::OpenOptions,
            io::{Read as _, Write as _},
            os::windows::fs::OpenOptionsExt,
            sync::atomic::{AtomicBool, Ordering},
            thread,
        };
        use windows_sys::Win32::{
            Foundation::GENERIC_WRITE, Storage::FileSystem::FILE_READ_ATTRIBUTES,
        };

        use ClaimProbeRefusal::*;
        const ACCEPTED: &[u8] = b"claim-pipe accepted\n";
        for (wire, gate, expected) in [
            (b"invalid\n".as_slice(), None, Shape),
            (
                b"claim-pipe probe 0123456789abcdef0123456789abcdef\n!",
                None,
                ExtraBytes,
            ),
            (b"", Some(MainIdentity), MainIdentity),
            (b"", Some(Deadline), Deadline),
            (b"", Some(PackageIdentity), PackageIdentity),
        ] {
            let id = super::super::private_nonce()?;
            let server = ElectronClaimPipe::listen(id.clone())?;
            let (inlet, inherited) =
                super::super::pipe(&format!(r"\\.\pipe\RelAiDesktop-{id}-checks"), false, true)?;
            let mut reply = OpenOptions::new()
                .write(true)
                .access_mode(GENERIC_WRITE | FILE_READ_ATTRIBUTES)
                .share_mode(0)
                .open(format!(r"\\.\pipe\RelAiDesktop-{id}-claim"))?;
            let activated = AtomicBool::new(false);
            let deadline = Instant::now() + INPUT_TIME;
            thread::scope(|scope| -> io::Result<()> {
                let on_acceptance = &activated;
                let peer = scope.spawn(move || {
                    let mut input = File::from(inherited);
                    let mut accepted = [0; ACCEPTED.len()];
                    input.read_exact(&mut accepted)?;
                    assert_eq!(accepted, ACCEPTED);
                    on_acceptance.store(true, Ordering::SeqCst);
                    if !wire.is_empty() {
                        reply.write_all(wire)?;
                    }
                    // Keep the same connected peer until broker rejection
                    // closes its inlet. A refusal sends no further bytes.
                    match input.read(&mut [0]) {
                        Ok(0) => Ok(()),
                        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
                        _ => Err(io::Error::other("Refused probe emitted an echo.")),
                    }
                });
                let rejected = Cell::new(false);
                let result = server.bind(&inlet, std::process::id(), &|| {
                    if let Some(reason) = gate.filter(|_| activated.load(Ordering::SeqCst)) {
                        assert!(
                            !rejected.replace(true),
                            "must not resample a failed owner gate"
                        );
                        return Err(reason);
                    }
                    (Instant::now() < deadline).then_some(()).ok_or(Deadline)
                });
                drop(inlet);
                peer.join().map_err(|_| refused())??;
                assert_eq!(result, Err(ClipboardRefusalStage::ClaimPipeProbe(expected)));
                Ok(())
            })?;
        }
        Ok(())
    }

    #[cfg(not(feature = "native-portable-main"))]
    #[test]
    fn claim_pipe_accepts_a_client_after_connect_is_pending() -> io::Result<()> {
        use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt, sync::mpsc, thread};
        use windows_sys::Win32::{
            Foundation::GENERIC_WRITE, Storage::FileSystem::FILE_READ_ATTRIBUTES,
        };

        let id = super::super::private_nonce()?;
        let pipe = ElectronClaimPipe::listen(id.clone())?;
        let (release, released) = mpsc::sync_channel(1);
        thread::scope(|scope| {
            let client = scope.spawn(move || {
                released.recv_timeout(INPUT_TIME).map_err(|_| refused())?;
                OpenOptions::new()
                    .write(true)
                    .access_mode(GENERIC_WRITE | FILE_READ_ATTRIBUTES)
                    .share_mode(0)
                    .open(format!(r"\\.\pipe\RelAiDesktop-{id}-claim"))
            });
            let deadline = Instant::now() + INPUT_TIME;
            let ticks = Cell::new(0_u32);
            let checked = || {
                if Instant::now() >= deadline {
                    return Err(refused());
                }
                let tick = ticks.get();
                ticks.set(tick + 1);
                if tick == 1 {
                    // The first check precedes submission. This second check
                    // occurs only after a pending wait; no client can have
                    // opened the instance before the server starts to listen.
                    release.try_send(()).map_err(|_| refused())?;
                }
                Ok(())
            };
            let latency = ClaimConnectTiming::default();
            assert_eq!(
                pipe.accept(std::process::id(), &checked, Some(&latency)),
                Ok(())
            );
            assert_eq!(
                latency.elapsed(Instant::now()).map(|row| row.post_checks),
                Some(3)
            );
            let client = client.join().map_err(|_| refused())??;
            drop(client);
            super::super::clipboard::require_broken_pipe(&pipe.read)
        })
    }

    #[cfg(all(
        not(feature = "portable-clipboard-turn"),
        not(feature = "native-portable-main")
    ))]
    fn inert_main_stage(exit_code: Option<i32>) -> &'static str {
        use windows_sys::Win32::Foundation::{
            STATUS_DLL_INIT_FAILED, STATUS_DLL_NOT_FOUND, STATUS_INVALID_IMAGE_FORMAT,
        };
        match exit_code {
            Some(0) => "clean-exit",
            Some(STATUS_DLL_NOT_FOUND) => "loader-dll-missing",
            Some(STATUS_DLL_INIT_FAILED) => "loader-dll-init",
            Some(STATUS_INVALID_IMAGE_FORMAT) => "loader-image-format",
            Some(70) => "entry-guard",
            Some(71) => "app-setup",
            Some(72) => "runtime-pin",
            Some(73) => "before-verifier",
            Some(74) => "verifier-spawn",
            Some(75) => "verifier-receipt",
            Some(76) => "pipe-connect",
            Some(77) => "pipe-connected",
            Some(78) => "pipe-error",
            Some(79) => "inert-retirement",
            Some(80) => "ordinary-stdout",
            Some(81) => "inert-role-layout",
            Some(86) => "inert-backend-measure",
            _ => "unclassified-exit",
        }
    }

    #[cfg(all(
        not(feature = "portable-clipboard-turn"),
        not(feature = "native-portable-main")
    ))]
    #[test]
    #[ignore = "requires the pinned Electron package on a disposable Windows runner"]
    fn claim_pipe_binds_pinned_electron_main_before_profile_frame() -> io::Result<()> {
        use sha2::{Digest, Sha256};
        use std::{
            fs,
            process::{Command, Stdio},
            thread,
        };

        let repository = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .ok_or_else(refused)?;
        let electron = repository.join("electron/node_modules/electron/dist/electron.exe");
        let fixture =
            repository.join("electron/scripts/installed-clipboard-launcher-inert-fixture.js");
        let id = super::super::private_nonce()?;
        let scratch = std::env::var_os("RUNNER_TEMP")
            .map(std::path::PathBuf::from)
            .filter(|path| path.is_absolute() && path.is_dir())
            .ok_or_else(|| {
                io::Error::other("Inert Electron Main requires its private runner scratch.")
            })?
            .join(format!("relai-claim-inert-{id}"));
        fs::create_dir(&scratch)?;
        let run = (|| {
            let claim = ElectronClaimPipe::listen(id.clone())?;
            let (input, inherited) =
                super::super::electron_main_inlet(&format!(r"\\.\pipe\RelAiDesktop-{id}-inert"))?;
            let retained_inlet = inherited.try_clone()?;
            let launcher = super::super::owned_current_process()?;
            let mut command = Command::new(&electron);
            command
                .arg(&fixture)
                .env_remove("ELECTRON_RUN_AS_NODE")
                .env_remove("REL_AI_STOCK_CLAIM_INERT_NO_INLET")
                .env("REL_AI_STOCK_CLAIM_INERT_ROOT", &scratch)
                .env("APPDATA", &scratch)
                .env("LOCALAPPDATA", &scratch)
                // This also matches the ordinary child's stdout isolation.
                // Main deliberately writes a benign line before its claim.
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let mut child = command.stdin(Stdio::from(File::from(inherited))).spawn()?;
            let deadline = Instant::now() + CLAIM_TIME;
            let pid = child.id();
            let check = || {
                (Instant::now() < deadline
                    && unsafe { GetProcessId(child.as_raw_handle()) } == pid
                    && unsafe { WaitForSingleObject(child.as_raw_handle(), 0) } == WAIT_TIMEOUT)
                    .then_some(())
                    .ok_or_else(refused)?;
                super::super::verify_pipe_endpoint(
                    &launcher,
                    retained_inlet.as_raw_handle(),
                    &retained_inlet,
                )
            };
            let transcript = (|| {
                overlapped::write(
                    &input,
                    claim.offer("windows-installed-electron", pid).as_bytes(),
                    &check,
                )
                .map_err(|_| io::Error::other("Inert claim offer did not reach Main."))?;
                claim
                    .bind(&input, pid, &|| {
                        check().map_err(|_| ClaimProbeRefusal::MainIdentity)
                    })
                    .map_err(|stage| {
                        io::Error::other(format!(
                            "Inert directional connection refused at {stage:?}."
                        ))
                    })?;
                let attached = || {
                    check()?;
                    claim.verify_peer(pid)
                };
                let line = read_frame(&claim.read, CONTROL_BYTES, &attached)
                    .map_err(|_| io::Error::other("Inert final claim frame was not received."))?;
                // This is a fixed nonexistent fixture path, never a user profile.
                let digest = format!("{:x}", Sha256::digest(br"C:\RelaiTest\profile\config.json"));
                check_claim(&line, &digest).map_err(|stage| {
                    io::Error::other(format!("Inert final claim refused at {stage:?}."))
                })?;
                overlapped::write(
                    &input,
                    b"{\"phase\":\"claimed\",\"version\":1}\n",
                    &attached,
                )
                .map_err(|_| io::Error::other("Inert claim ACK did not reach Main."))?;
                // The real ACK's write completion need not imply that Main
                // received it. The inert fixture keeps its reply live until
                // this test-only receipt has crossed the same connection.
                const RECEIPT: &[u8] = b"inert-claim-received\n";
                let receipt = read_frame(&claim.read, RECEIPT.len(), &attached)
                    .map_err(|_| io::Error::other("Inert Main did not confirm receipt."))?;
                if receipt.as_slice() != RECEIPT {
                    return Err(io::Error::other("Inert Main returned an invalid receipt."));
                }
                Ok(())
            })();
            // End the original inlet only after Main consumed the ACK.
            drop(input);
            let completed = match transcript {
                Ok(()) => (|| loop {
                    if let Some(exit) = child.try_wait()? {
                        if !exit.success() {
                            break Err(io::Error::other(format!(
                                "Inert Electron Main did not close cleanly (stage={}).",
                                inert_main_stage(exit.code())
                            )));
                        }
                        break super::super::clipboard::require_broken_pipe(&claim.read);
                    }
                    if Instant::now() >= deadline {
                        break Err(io::Error::other(
                            "Inert Electron Main did not retire in bounds.",
                        ));
                    }
                    thread::sleep(Duration::from_millis(10));
                })(),
                Err(error) => {
                    let stage = match child.try_wait() {
                        Ok(Some(exit)) => inert_main_stage(exit.code()),
                        Ok(None) => "main-still-live",
                        Err(_) => "status-unavailable",
                    };
                    Err(io::Error::other(format!(
                        "{error} (inert-main-stage={stage})."
                    )))
                }
            };
            if completed.is_err() {
                let _ = child.kill();
                let _ = child.wait();
            }
            completed?;
            // A fresh real Electron Main using the same production opener
            // must refuse a NUL inlet before launching its verifier or
            // opening any reply socket. No retry of the prior generation.
            let rejected_profile = scratch.join("without-inlet");
            fs::create_dir(&rejected_profile)?;
            let mut rejected = command
                .env("REL_AI_STOCK_CLAIM_INERT_NO_INLET", "1")
                .env("REL_AI_STOCK_CLAIM_INERT_ROOT", &rejected_profile)
                .env("APPDATA", &rejected_profile)
                .env("LOCALAPPDATA", &rejected_profile)
                .stdin(Stdio::null())
                .spawn()?;
            let retired = (|| {
                if unsafe {
                    WaitForSingleObject(rejected.as_raw_handle(), CLAIM_TIME.as_millis() as u32)
                } != WAIT_OBJECT_0
                {
                    return Err(io::Error::other(
                        "Inert Main without a pipe did not retire.",
                    ));
                }
                let exit = rejected.wait()?;
                if !exit.success() {
                    return Err(io::Error::other(format!(
                        "Inert Main without a pipe did not verify refusal (stage={}).",
                        inert_main_stage(exit.code())
                    )));
                }
                Ok(())
            })();
            if retired.is_err() {
                let _ = rejected.kill();
                let _ = rejected.wait();
            }
            retired
        })();
        let cleanup = fs::remove_dir_all(scratch);
        run.and(cleanup)
    }

    #[test]
    fn claim_and_callback_must_match_exact_profile_and_phase() {
        // SHA-256 over win32.resolve(serviceCwd, override) in the stock
        // fixture shape. The ASCII hash and JSON are Main's actual wire format.
        use relai_config_domain::ConfigLocation;
        use sha2::{Digest, Sha256};
        let fixture = r"D:\a\_temp\relai-release-install-fixture\bootstrap-state\config.json";
        let selected = ConfigLocation::from_parts(
            r"C:\Users\fixture".into(),
            r"D:\a\_temp\relai-release-install-fixture".into(),
            Some(fixture.into()),
            None,
        )
        .unwrap();
        let profile = format!(
            "{:x}",
            Sha256::digest(selected.absolute_path().to_str().unwrap().as_bytes())
        );
        assert_eq!(
            check_claim(
                b"{\"phase\":\"claim\",\"version\":1,\"profileSha256\":\"22355dad378d72b5e1753b538f30cc4f36368c6c61ee17114bca679b8232f1e4\"}\n",
                &profile,
            ),
            Ok(())
        );
        assert_eq!(
            check_claim(
                b"{\"phase\":\"claim\",\"version\":1,\"profileSha256\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"}\n",
                &profile,
            ),
            Err(ClipboardRefusalStage::ClaimProfileMismatch)
        );
        use ClipboardRefusalStage::*;
        let bad: &[(&[u8], ClipboardRefusalStage)] = &[
            (b"\xff\n", ClaimDecodeEncoding),
            (b"\r\n", ClaimDecodePrefix),
            (b"not a claim\n", ClaimDecodePrefix),
            (b"{\"phase\":\n", ClaimDecodeSyntax),
            (b"{\"phase\":\"claim\",\"version\":1,\"profileSha256\":\"opaque\"}\n", ClaimDecodeDigest),
            (b"{\"phase\":\"claimed\",\"version\":1,\"profileSha256\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"}\n", ClaimDecodeProtocol),
            (b"{\"phase\":\"claim\",\"version\":2,\"profileSha256\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"}\n", ClaimDecodeProtocol),
            (b"{\"phase\":\"claim\",\"version\":1,\"profile_sha256\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"}\n", ClaimDecodeSchema),
            (b"{\"phase\":\"claim\",\"version\":1,\"profileSha256\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"config\":\"fixture\"}\n", ClaimDecodeSchema),
            (b"{\"phase\":\"claim\",\"version\":1,\"profileSha256\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"profileSha256\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"}\n", ClaimDecodeSchema),
        ];
        for (line, stage) in bad {
            assert_eq!(check_claim(line, &profile), Err(*stage));
        }
        assert!(matches_reply(
            b"{\"phase\":\"started\",\"requestId\":\"a\",\"ok\":true}",
            "started",
            "a"
        ));
        assert!(!matches_reply(
            b"{\"phase\":\"recheck\",\"requestId\":\"a\",\"ok\":true}",
            "started",
            "a"
        ));
        assert!(!matches_reply(
            b"{\"phase\":\"started\",\"requestId\":\"b\",\"ok\":true}",
            "started",
            "a"
        ));
        assert!(!matches_reply(
            b"{\"phase\":\"started\",\"requestId\":\"a\",\"ok\":false}",
            "started",
            "a"
        ));
    }
}
