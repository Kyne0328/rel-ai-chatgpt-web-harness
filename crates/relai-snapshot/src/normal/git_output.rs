//! Bounded output collection for Snapshot's one Git status child.
//!
//! Drain while the process runs: waiting for exit first deadlocks once the
//! child's pipe fills. Keep the pipe nonblocking so a slow child or inherited
//! write handle cannot outlive the same observation deadline. No reader thread
//! or detached continuation survives a call.
use std::io::{self, Read};
use std::process::{ChildStdout, Command};
use std::thread;
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(5);

pub(super) fn collect(command: &mut Command, limit: usize, timeout: Duration) -> Option<Vec<u8>> {
    let mut child = command.spawn().ok()?;
    let deadline = Instant::now() + timeout;
    let result = (|| {
        let mut stdout = child.stdout.take()?;
        prepare(&stdout).ok()?;
        let mut bytes = Vec::new();
        let mut buffer = [0; 8_192];
        let mut eof = false;
        let mut status = None;
        loop {
            if Instant::now() >= deadline {
                return None;
            }
            let mut progressed = false;
            if !eof {
                match read_available(&mut stdout, &mut buffer).ok()? {
                    Some(0) => eof = true,
                    Some(count) => {
                        if count > limit - bytes.len() {
                            return None;
                        }
                        bytes.extend_from_slice(&buffer[..count]);
                        progressed = true;
                    }
                    None => (),
                }
            }
            if status.is_none() {
                status = match child.try_wait() {
                    Ok(status) => status,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => None,
                    Err(_) => return None,
                };
            }
            if let Some(status) = status {
                if !status.success() {
                    return None;
                }
                if eof {
                    return Some(bytes);
                }
            }
            if !progressed {
                thread::sleep(TICK.min(deadline.saturating_duration_since(Instant::now())));
            }
        }
    })();
    if result.is_none() {
        // Preserve the existing owned-child cleanup. Never leave Git running
        // after timeout, overflow, pipe failure, or unsuccessful completion.
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(unix)]
fn prepare(stdout: &ChildStdout) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let fd = stdout.as_raw_fd();
    // SAFETY: stdout owns the descriptor for both calls. Only its read end is
    // changed, matching the existing bounded Git probe's collection pattern.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(unix)]
fn read_available(stdout: &mut ChildStdout, buffer: &mut [u8]) -> io::Result<Option<usize>> {
    match stdout.read(buffer) {
        Ok(count) => Ok(Some(count)),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

#[cfg(windows)]
fn prepare(_stdout: &ChildStdout) -> io::Result<()> {
    Ok(())
}

#[cfg(windows)]
fn read_available(stdout: &mut ChildStdout, buffer: &mut [u8]) -> io::Result<Option<usize>> {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn PeekNamedPipe(
            pipe: *mut c_void,
            buffer: *mut c_void,
            buffer_size: u32,
            bytes_read: *mut u32,
            bytes_available: *mut u32,
            bytes_left: *mut u32,
        ) -> i32;
    }
    let mut available = 0;
    // SAFETY: stdout holds a live anonymous-pipe handle. The only output
    // pointer is valid for one u32. This call does not consume pipe bytes.
    let peeked = unsafe {
        PeekNamedPipe(
            stdout.as_raw_handle(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            &mut available,
            std::ptr::null_mut(),
        )
    };
    if peeked == 0 {
        let error = io::Error::last_os_error();
        // ERROR_BROKEN_PIPE is anonymous-pipe EOF after the last writer closes.
        return if error.raw_os_error() == Some(109) {
            Ok(Some(0))
        } else {
            Err(error)
        };
    }
    if available == 0 {
        return Ok(None);
    }
    // This is the pipe's only reader, so the observed available byte count
    // cannot be consumed by another thread between the peek and the read.
    let count = buffer.len().min(available as usize);
    stdout.read(&mut buffer[..count]).map(Some)
}

#[cfg(not(any(unix, windows)))]
fn prepare(_stdout: &ChildStdout) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Git pipe observation unavailable",
    ))
}

#[cfg(not(any(unix, windows)))]
fn read_available(_stdout: &mut ChildStdout, _buffer: &mut [u8]) -> io::Result<Option<usize>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Git pipe observation unavailable",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::process::Stdio;

    const CHILD_MODE: &str = "RELAI_SNAPSHOT_GIT_OUTPUT_FIXTURE";
    const PAYLOAD: usize = 128 * 1024;

    fn fixture(mode: &str) -> Command {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "normal::git_output::tests::output_fixture_child",
                "--ignored",
                "--nocapture",
            ])
            .env(CHILD_MODE, mode)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        child
    }

    #[test]
    #[ignore = "only invoked as a bounded child by the output collection tests"]
    fn output_fixture_child() {
        match std::env::var(CHILD_MODE).as_deref() {
            Ok("output") => std::io::stdout().write_all(&vec![0xa5; PAYLOAD]).unwrap(),
            Ok("sleep") => thread::sleep(Duration::from_secs(30)),
            Ok("failure") => std::process::exit(7),
            _ => (),
        }
    }

    #[test]
    fn drains_more_than_pipe_capacity_before_exit() {
        let bytes = collect(
            &mut fixture("output"),
            PAYLOAD + 1024,
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(bytes.iter().filter(|byte| **byte == 0xa5).count(), PAYLOAD);
    }

    #[test]
    fn refuses_overflow_and_failed_child_without_partial_output() {
        assert!(collect(&mut fixture("output"), 1024, Duration::from_secs(5)).is_none());
        assert!(collect(&mut fixture("failure"), 1024, Duration::from_secs(5)).is_none());
    }

    #[test]
    fn timeout_stops_owned_child_instead_of_waiting_for_pipe_eof() {
        let start = Instant::now();
        assert!(collect(&mut fixture("sleep"), 1024, Duration::from_millis(100)).is_none());
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
