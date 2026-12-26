//! One service-local result, vouched for by an exact supervised child.
//! No outcome here is a desktop close intent or launch permission.
use std::{
    fs::File,
    io::{Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle},
    ptr::null_mut,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_BROKEN_PIPE, ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING, GetLastError,
        INVALID_HANDLE_VALUE,
    },
    Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
    Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX},
    System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, PIPE_NOWAIT,
        PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PeekNamedPipe,
    },
};

const LIMIT: usize = 96;
const POLL: Duration = Duration::from_millis(10);
const ACK: &[u8] = b"\x06";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IdleDrainReply {
    Busy,
    Drained,
    Unconfirmed,
}

fn name(id: &str) -> String {
    format!(r"\\.\pipe\relai-idle-drain-{id}")
}

fn listener(id: &str) -> Option<File> {
    let wide: Vec<_> = name(id).encode_utf16().chain([0]).collect();
    // SAFETY: buffers remain live. The first-instance bit prevents using a
    // preexisting slot, and the server never accepts a remote machine.
    let handle = unsafe {
        CreateNamedPipeW(
            wide.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            LIMIT as u32,
            LIMIT as u32,
            0,
            null_mut(),
        )
    };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return None;
    }
    // SAFETY: exactly one owned transfer of this newly created handle.
    Some(unsafe { File::from_raw_handle(handle) })
}

fn decode(frame: &[u8], id: &str) -> Option<IdleDrainReply> {
    let suffix = frame
        .strip_prefix(b"idle-drain ")?
        .strip_prefix(id.as_bytes())?;
    Some(match suffix {
        b" busy\n" => IdleDrainReply::Busy,
        b" drained\n" => IdleDrainReply::Drained,
        b" unconfirmed\n" => IdleDrainReply::Unconfirmed,
        _ => return None,
    })
}

fn receive(
    mut pipe: File,
    child_pid: u32,
    id: &str,
    valid: impl Fn() -> bool,
) -> Option<IdleDrainReply> {
    let handle = pipe.as_raw_handle();
    loop {
        if !valid() {
            return None;
        }
        // SAFETY: the original nonblocking server handle is still held.
        if unsafe { ConnectNamedPipe(handle, null_mut()) } != 0 {
            break;
        }
        match unsafe { GetLastError() } {
            ERROR_PIPE_CONNECTED => break,
            ERROR_PIPE_LISTENING => thread::sleep(POLL),
            _ => return None,
        }
    }
    let mut pid = 0u32;
    // SAFETY: use the kernel peer on this very connection, not a PID or
    // process path sent by the client. Supervisor retains its Child handle.
    if unsafe { GetNamedPipeClientProcessId(handle, &mut pid) } == 0 || pid != child_pid {
        return None;
    }
    let mut frame = [0u8; LIMIT];
    let mut used = 0;
    let mut reply = None;
    while valid() {
        let mut avail = 0u32;
        // SAFETY: bounded inspection on the single local server handle.
        if unsafe { PeekNamedPipe(handle, null_mut(), 0, null_mut(), &mut avail, null_mut()) } == 0
        {
            // A complete frame is not sufficient: the live peer was
            // checked above and must close without another byte.
            return match unsafe { GetLastError() } {
                ERROR_BROKEN_PIPE if valid() => reply,
                _ => None,
            };
        }
        if avail == 0 {
            thread::sleep(POLL);
            continue;
        }
        if reply.is_some() || avail as usize > LIMIT - used {
            return None;
        }
        let read = pipe.read(&mut frame[used..used + avail as usize]).ok()?;
        if read == 0 {
            return None;
        }
        used += read;
        if frame[..used].contains(&b'\n') {
            reply = Some(decode(&frame[..used], id)?);
            pipe.write_all(ACK).ok()?;
        }
    }
    None
}

pub(super) fn request(
    input: &mut impl Write,
    child_pid: u32,
    timeout: Duration,
    current: impl Fn() -> bool,
) -> Option<IdleDrainReply> {
    if child_pid == 0 || !current() {
        return None;
    }
    let mut entropy = [0u8; 32];
    // SAFETY: the documented system RNG writes only this local buffer.
    if unsafe {
        BCryptGenRandom(
            null_mut(),
            entropy.as_mut_ptr(),
            32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    } < 0
    {
        return None;
    }
    let id: String = entropy.iter().map(|byte| format!("{byte:02x}")).collect();
    let pipe = listener(&id)?;
    let deadline = Instant::now() + timeout;
    let valid = || Instant::now() < deadline && current();
    if !valid() {
        return None;
    }
    // Only an owner-generated fixed-shape nonce, no path or user value.
    input
        .write_all(format!("idle-drain {id}\n").as_bytes())
        .ok()?;
    input.flush().ok()?;
    receive(pipe, child_pid, &id, valid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;

    #[test]
    fn only_exact_current_bounded_reply_is_accepted() {
        let id = "f".repeat(64);
        let answer = format!("idle-drain {id} drained\n");
        assert_eq!(
            decode(answer.as_bytes(), &id),
            Some(IdleDrainReply::Drained)
        );
        for invalid in [
            answer.trim_end().to_owned(),
            answer.replace("drained", "ready"),
            answer.replace('\n', "\r\n"),
            answer.clone() + "x",
            answer.replace(&id, &"a".repeat(64)),
        ] {
            assert_eq!(decode(invalid.as_bytes(), &id), None);
        }
    }

    #[test]
    fn foreign_pid_and_early_close_never_issue_a_drained_reply() {
        for (suffix, pid, send_frame, expect_ack, expected) in [
            (
                "a",
                std::process::id(),
                true,
                true,
                Some(IdleDrainReply::Drained),
            ),
            ("b", std::process::id().wrapping_add(1), true, false, None),
            ("c", std::process::id(), false, false, None),
        ] {
            let id = format!("{:08x}{:055}{suffix}", std::process::id(), 0);
            let pipe = listener(&id).unwrap();
            let target = name(&id);
            let frame = format!("idle-drain {id} drained\n");
            let child = thread::spawn(move || {
                let mut peer = OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(target)
                    .unwrap();
                if !send_frame {
                    return;
                }
                let mut ack = [0];
                let delivered = peer.write_all(frame.as_bytes()).is_ok()
                    && peer.read_exact(&mut ack).is_ok()
                    && ack == ACK;
                assert_eq!(delivered, expect_ack);
            });
            let deadline = Instant::now() + Duration::from_secs(2);
            assert_eq!(
                receive(pipe, pid, &id, || Instant::now() < deadline),
                expected
            );
            child.join().unwrap();
        }
    }
}
