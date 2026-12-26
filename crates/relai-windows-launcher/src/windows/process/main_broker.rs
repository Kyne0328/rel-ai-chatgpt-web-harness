//! The single measured Electron Main generation, not a public listener.
//! Both client handles originate in this launcher. Never reconnect or use a
//! PID, pipe name, path, or authorization callback supplied by a frame.
use super::{
    Child, PinnedImage,
    clipboard::{ClipboardChallenge, REQUEST_BYTES, checked_request, read_frame, run_clipboard},
    overlapped, refused, verify_pipe_endpoint,
};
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
            let _ = writeln!(
                io::stderr().lock(),
                "REL_AI_ACCEPTANCE_CLIPBOARD_REFUSAL={phase}"
            );
        }
    }
}

pub(super) struct MainGeneration {
    input: OwnedHandle,
    output: OwnedHandle,
}

impl MainGeneration {
    pub(super) fn retain(input: OwnedHandle, output: OwnedHandle) -> io::Result<Self> {
        // Preserve witnesses after CreateProcess, never as inheritable ends
        // of the worker or any later process spawned by this launcher.
        for handle in [&input, &output] {
            if unsafe { SetHandleInformation(handle.as_raw_handle(), HANDLE_FLAG_INHERIT, 0) } == 0
            {
                return Err(refused());
            }
        }
        Ok(Self { input, output })
    }

    fn verify(&self, child: &Child) -> io::Result<()> {
        let process = child.process.as_raw_handle();
        // Refer to the original retained process and its two exact inherited
        // kernel object entries. A PID, role frame, or stdout alone is not
        // issuer evidence, and the local copies cannot be used to infer EOF.
        if child.thread.is_some()
            || unsafe {
                GetProcessId(process) != child.child_id
                    || WaitForSingleObject(process, 0) != WAIT_TIMEOUT
            }
        {
            return Err(refused());
        }
        verify_pipe_endpoint(&child.process, self.input.as_raw_handle(), &self.input)?;
        verify_pipe_endpoint(&child.process, self.output.as_raw_handle(), &self.output)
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
        return Err(refused());
    }
    Ok(bytes)
}

impl Child {
    fn main_output(&self) -> io::Result<&File> {
        self.stdout.as_ref().ok_or_else(refused)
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
        let check = || {
            self.verify_original_main()?;
            (Instant::now() < deadline && current_package())
                .then_some(())
                .ok_or_else(refused)
        };
        // This is still the existing diagnostic, not a capability offer;
        // measured Main separately verifies its numeric stdio duplicate via
        // the pinned backend before sending a claim. Parent pins stay held.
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
        let startup = format!(
            "{{\"version\":1,\"installedBootstrap\":{{\"role\":\"{role}\",\"electronPid\":{}}}}}\n",
            self.child_id,
        );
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
        let claim = read_frame(self.main_output()?, CONTROL_BYTES, &check)
            .inspect_err(|_| ClipboardRefusalStage::ClaimFrame.record())?;
        check_claim(&claim, profile_sha).map_err(|stage| {
            stage.record();
            refused()
        })?;
        check().inspect_err(|_| ClipboardRefusalStage::ClaimAck.record())?;
        overlapped::write(
            &self.stdin,
            b"{\"phase\":\"claimed\",\"version\":1}\n",
            &check,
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
                self.verify_original_main()?;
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
            self.verify_original_main()?;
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
            overlapped::write(&self.stdin, acknowledgement.as_bytes(), &|| {
                check()?;
                (Instant::now() < deadline && available(input)? == 0)
                    .then_some(())
                    .ok_or_else(refused)
            })?;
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
        if available(self.main_output()?)? != 0 {
            return Err(refused());
        }
        self.wait()
    }

    pub(in crate::windows) fn close_main_carrier(&mut self) {
        self.main_generation.take();
        // End only launcher→Main control channel. Electron's process.stdout
        // still has unrelated logging call sites; discard bytes until exact
        // exit without parsing, reconnecting, or logging them ourselves.
        unsafe { DisconnectNamedPipe(self.stdin.as_raw_handle()) };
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
