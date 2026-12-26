//! One backend process for one already-admitted Clipboard effect. Neither
//! this carrier nor its terminal ACK supplies application/Work authority.
use super::main_broker::ClipboardRefusalStage;
use super::{Child, PinnedImage, overlapped, owned, refused};
mod protocol;
pub(super) use protocol::{REQUEST_BYTES, checked_request};
use protocol::{Request, WorkerFrame, known_error, successful_result};
use std::{
    cell::Cell,
    fs::File,
    io,
    mem::size_of_val,
    os::windows::io::{AsRawHandle, OwnedHandle},
    path::Path,
    ptr::{null, null_mut},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{ERROR_BROKEN_PIPE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        JobObjects::{
            CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicAccountingInformation,
            JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
            TerminateJobObject,
        },
        Pipes::PeekNamedPipe,
        Threading::{GetExitCodeProcess, WaitForSingleObject},
    },
};
use zeroize::Zeroizing;

const WORKER: &str = "--desktop-clipboard-launcher-worker";
pub(super) const TERMINAL_BYTES: usize = 400 * 1024;
const MAX_CHALLENGES: usize = 128;
const DRAIN: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum ClipboardChallenge {
    Recheck,
    Started,
}

/// Physical worker retirement and a verified terminal are separate claims.
/// Failure never returns a fabricated terminal or a retry instruction.
pub(super) struct ClipboardTurn {
    pub(super) retired: bool,
    pub(super) terminal: Option<Zeroizing<Vec<u8>>>,
    pub(super) worker_pid: Option<u32>,
}

struct ClipboardJob(OwnedHandle);
impl ClipboardJob {
    fn new() -> io::Result<Self> {
        // Unnamed, non-inherited, no SILENT_BREAKAWAY/BREAKAWAY_OK. Only the
        // fixed child is associated via JOB_LIST while still suspended.
        let job = owned(unsafe { CreateJobObjectW(null(), null()) })?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
        if unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
        } == 0
        {
            return Err(refused());
        }
        Ok(Self(job))
    }

    fn require_member(&self, child: &Child) -> io::Result<()> {
        let mut member = 0;
        if unsafe {
            IsProcessInJob(
                child.process.as_raw_handle(),
                self.0.as_raw_handle(),
                &mut member,
            )
        } == 0
            || member == 0
            || self.active()? != 1
        {
            return Err(refused());
        }
        Ok(())
    }

    fn active(&self) -> io::Result<u32> {
        let mut counts = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        if unsafe {
            QueryInformationJobObject(
                self.0.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                (&raw mut counts).cast(),
                size_of_val(&counts) as u32,
                null_mut(),
            )
        } == 0
        {
            return Err(refused());
        }
        Ok(counts.ActiveProcesses)
    }

    fn join(&self, child: &mut Child, check: &dyn Fn() -> io::Result<()>) -> io::Result<u32> {
        let deadline = Instant::now() + DRAIN;
        loop {
            check()?;
            if Instant::now() >= deadline {
                return Err(refused());
            }
            let state = unsafe { WaitForSingleObject(child.process.as_raw_handle(), 25) };
            match state {
                WAIT_OBJECT_0 if self.active()? == 0 => break,
                WAIT_OBJECT_0 => std::thread::sleep(Duration::from_millis(5)),
                WAIT_TIMEOUT => {}
                _ => return Err(refused()),
            }
        }
        let mut status = 78;
        if unsafe { GetExitCodeProcess(child.process.as_raw_handle(), &mut status) } == 0 {
            return Err(refused());
        }
        child.complete = true;
        Ok(status)
    }

    fn stop(&self, child: &mut Child) -> bool {
        // Stop the retained original Job, never a process found by PID.
        // Failed Job termination is not reported as retirement without the
        // independent exact join. Kill-on-close is only a last resort.
        unsafe { TerminateJobObject(self.0.as_raw_handle(), 78) };
        self.join(child, &|| Ok(())).is_ok()
            && child
                .stdout
                .as_ref()
                .is_some_and(|output| require_broken_pipe(output).is_ok())
    }
}

// This deadline also applies while the original owner callback is pending;
// action authority is not allowed to extend the lifetime of the worker job.
struct Watchdog {
    done: Option<mpsc::SyncSender<()>>,
    task: Option<thread::JoinHandle<()>>,
}
impl Watchdog {
    fn start(job: &ClipboardJob, deadline: Instant) -> io::Result<Self> {
        let exact_job = job.0.try_clone()?;
        let (done, wake) = mpsc::sync_channel(1);
        let task = thread::Builder::new()
            .name("installed-clipboard-worker-deadline".into())
            .spawn(move || {
                if wake
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .is_err()
                {
                    // SAFETY: only the held original (unnamed) job is targeted.
                    unsafe { TerminateJobObject(exact_job.as_raw_handle(), 78) };
                }
            })?;
        Ok(Self {
            done: Some(done),
            task: Some(task),
        })
    }
}
impl Drop for Watchdog {
    fn drop(&mut self) {
        if let Some(done) = self.done.take() {
            let _ = done.try_send(());
        }
        if let Some(task) = self.task.take() {
            let _ = task.join();
        }
    }
}

pub(super) fn read_frame(
    file: &File,
    cap: usize,
    check: &dyn Fn() -> io::Result<()>,
) -> io::Result<Zeroizing<Vec<u8>>> {
    let mut output = Zeroizing::new(Vec::new());
    let mut chunk = Zeroizing::new([0; 4096]);
    loop {
        let room = (cap - output.len()).min(chunk.len());
        if room == 0 {
            return Err(refused());
        }
        let n = overlapped::read(file, &mut chunk[..room], check)?;
        let bytes = &chunk[..n];
        if let Some(newline) = bytes.iter().position(|byte| *byte == b'\n') {
            // The worker only sends one challenge, or one terminal, then
            // waits. Pipelined/trailing bytes cannot be another valid frame.
            if newline + 1 != n {
                return Err(refused());
            }
            output.extend_from_slice(bytes);
            return Ok(output);
        }
        output.extend_from_slice(bytes);
    }
}

pub(super) fn require_broken_pipe(file: &File) -> io::Result<()> {
    let ok = unsafe {
        PeekNamedPipe(
            file.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            null_mut(),
        )
    };
    if ok != 0 || io::Error::last_os_error().raw_os_error() != Some(ERROR_BROKEN_PIPE as i32) {
        return Err(refused());
    }
    Ok(())
}

fn exchange(
    child: &Child,
    request: &Request,
    raw: &[u8],
    deadline: Instant,
    check: &dyn Fn() -> io::Result<()>,
    challenge: &mut dyn FnMut(ClipboardChallenge, &str, Instant) -> io::Result<()>,
    stage: &Cell<ClipboardRefusalStage>,
) -> io::Result<Zeroizing<Vec<u8>>> {
    let input = &child.stdin;
    let output = child.stdout.as_ref().ok_or_else(refused)?;
    let request_id = &request.request_id;
    let mut rechecked = false;
    let mut started = false;
    stage.set(ClipboardRefusalStage::WorkerFirstFrame);
    overlapped::write(input, raw, check)?;
    for _ in 0..=MAX_CHALLENGES {
        if rechecked {
            stage.set(ClipboardRefusalStage::WorkerEffect);
        }
        let bytes = read_frame(output, TERMINAL_BYTES, check)?;
        let frame: WorkerFrame = serde_json::from_slice(&bytes).map_err(|_| refused())?;
        let (kind, phase) = match frame {
            WorkerFrame::Recheck { request_id: reply } if &reply == request_id => {
                rechecked = true;
                (ClipboardChallenge::Recheck, "recheck")
            }
            WorkerFrame::Started { request_id: reply }
                if &reply == request_id && rechecked && !started =>
            {
                started = true;
                (ClipboardChallenge::Started, "started")
            }
            WorkerFrame::Result {
                request_id: reply,
                ok,
                result,
                error,
            } if &reply == request_id => {
                if !(match (ok, result, error) {
                    (true, Some(result), None) => {
                        started && successful_result(&result, request.action)
                    }
                    (false, None, Some(error)) => known_error(&error, request.action, started),
                    _ => false,
                }) {
                    return Err(refused());
                }
                // A clean denial before the first request recheck is
                // distinct from a broken worker or a refusal by Utility.
                stage.set(if ok {
                    ClipboardRefusalStage::WorkerDrain
                } else if !rechecked {
                    ClipboardRefusalStage::WorkerPrecheck
                } else {
                    ClipboardRefusalStage::WorkerEffect
                });
                let ack = format!("{{\"phase\":\"received\",\"requestId\":\"{request_id}\"}}\n");
                overlapped::write(input, ack.as_bytes(), check)?;
                return Ok(bytes);
            }
            _ => return Err(refused()),
        };
        // The caller must forward the phase to the original live queue
        // owner, bounded by this same absolute deadline. Never answer a
        // queued challenge from a cached or inferred approval.
        stage.set(match kind {
            ClipboardChallenge::Recheck => ClipboardRefusalStage::OwnerRecheck,
            ClipboardChallenge::Started => ClipboardRefusalStage::OwnerStarted,
        });
        check()?;
        challenge(kind, request_id, deadline)?;
        check()?;
        let reply =
            format!("{{\"phase\":\"{phase}\",\"requestId\":\"{request_id}\",\"ok\":true}}\n");
        overlapped::write(input, reply.as_bytes(), check)?;
    }
    Err(refused())
}

pub(super) fn run_clipboard(
    image: &PinnedImage,
    root: &Path,
    raw: &[u8],
    current: &dyn Fn() -> bool,
    challenge: &mut dyn FnMut(ClipboardChallenge, &str, Instant) -> io::Result<()>,
    stage: &Cell<ClipboardRefusalStage>,
) -> io::Result<ClipboardTurn> {
    let request = Request::parse(raw)?;
    let deadline = Instant::now() + Duration::from_millis(request.timeout_ms.unwrap_or(8_000));
    let check = || {
        if !current() || Instant::now() >= deadline {
            return Err(refused());
        }
        image.verify_named()?;
        if !current() || Instant::now() >= deadline {
            return Err(refused());
        }
        Ok(())
    };
    check()?;
    stage.set(ClipboardRefusalStage::WorkerLaunch);
    let job = ClipboardJob::new()?;
    let mut child = Child::suspended_worker(image, root, WORKER, &job.0)?;
    stage.set(ClipboardRefusalStage::WorkerCustody);
    if child
        .verify_image(image)
        .and_then(|()| job.require_member(&child))
        .and_then(|()| check())
        .is_err()
    {
        return Ok(ClipboardTurn {
            retired: job.stop(&mut child),
            terminal: None,
            worker_pid: None,
        });
    }
    let Ok(_watchdog) = Watchdog::start(&job, deadline) else {
        return Ok(ClipboardTurn {
            retired: job.stop(&mut child),
            terminal: None,
            worker_pid: None,
        });
    };
    stage.set(ClipboardRefusalStage::WorkerResume);
    let mut child = match child.resume() {
        Ok(child) => child,
        // Drop kills/waits the exact root and the Job closes, but neither is
        // success-path retirement confirmation.
        Err(_) => {
            return Ok(ClipboardTurn {
                retired: false,
                terminal: None,
                worker_pid: None,
            });
        }
    };
    let terminal = exchange(&child, &request, raw, deadline, &check, challenge, stage);
    if let Ok(terminal) = terminal {
        if let Ok(status) = job.join(&mut child, &check) {
            let output = child.stdout.as_ref().ok_or_else(refused)?;
            let retired = require_broken_pipe(output).is_ok();
            let terminal = (status == 0 && retired && check().is_ok()).then_some(terminal);
            let worker_pid = terminal.as_ref().map(|_| child.child_id);
            return Ok(ClipboardTurn {
                retired,
                terminal,
                worker_pid,
            });
        }
    }
    Ok(ClipboardTurn {
        retired: job.stop(&mut child),
        terminal: None,
        worker_pid: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ExpectedImage, StartMode};
    use relai_config_domain::PinnedWindowsDirectory;
    #[test]
    #[ignore = "requires the exact archived Windows backend fixture, not a clipboard turn"]
    fn inert_archived_image_is_created_inside_exact_worker_job() {
        use std::path::PathBuf;
        let root = PathBuf::from(std::env::var_os("RELAI_WINDOWS_BOOTSTRAP_TEST_ROOT").unwrap());
        let directory = root.join(crate::windows::BACKEND_DIR);
        let expected = ExpectedImage::compiled_backend().unwrap();
        PinnedWindowsDirectory::with_named_directory(&directory, || {
            let image =
                PinnedImage::open(&directory.join(crate::windows::BACKEND), &expected).unwrap();
            let job = ClipboardJob::new().unwrap();
            let mut child = Child::suspended_worker(
                &image,
                &root,
                StartMode::InertBackendHelp.argument(),
                &job.0,
            )
            .unwrap();
            child.verify_image(&image).unwrap();
            job.require_member(&child).unwrap();
            // Inert and still suspended: stop the real Job without touching
            // Clipboard or an ordinary application's process.
            assert!(job.stop(&mut child));
            assert_eq!(job.active().unwrap(), 0);
        })
        .unwrap();
    }
}
