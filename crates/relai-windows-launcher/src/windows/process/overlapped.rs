//! Checked I/O on the held end of a local pipe. A deadline can cancel an
//! operation, but cannot release memory before the exact completion retires.
use super::{owned, refused};
use std::{
    cell::{Cell, UnsafeCell},
    fs::File,
    io,
    os::windows::io::{AsRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, HANDLE, WAIT_OBJECT_0,
        WAIT_TIMEOUT,
    },
    Storage::FileSystem::{ReadFile, WriteFile},
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Pipes::ConnectNamedPipe,
        Threading::{CreateEventW, INFINITE, WaitForSingleObject},
    },
};

const IO_CHECK_MS: u32 = 25;
const IO_CHUNK: usize = 16 * 1024;

fn event() -> io::Result<OwnedHandle> {
    // SAFETY: anonymous initially unsignalled event, newly owned on success.
    owned(unsafe { CreateEventW(null(), 1, 0, null()) })
}

struct Operation<'a> {
    handle: HANDLE,
    event: &'a OwnedHandle,
    // Windows can write Internal/InternalHigh after submission. The storage
    // lives separately and outside this guard. Never form a Rust reference
    // to the structure itself while its raw address belongs to the kernel.
    overlapped: &'a UnsafeCell<OVERLAPPED>,
    pending: bool,
}

impl Drop for Operation<'_> {
    fn drop(&mut self) {
        if self.pending {
            let pending = self.overlapped.get();
            // CancelIoEx may race successful completion. The deadline is
            // not permission to free kernel-writable buffers. Wait for the
            // exact private manual-reset event, including during unwind.
            // SAFETY: the borrowed event, pipe and overlapped slice live
            // until this guard returns; no other operation uses the event.
            unsafe {
                CancelIoEx(self.handle, pending);
                if WaitForSingleObject(self.event.as_raw_handle(), INFINITE) != WAIT_OBJECT_0 {
                    // The owned event should be waitable. Do not unwind and
                    // free storage if Windows cannot establish completion.
                    std::process::abort();
                }
                let mut ignored = 0;
                if GetOverlappedResult(self.handle, pending, &mut ignored, 0) == 0
                    && matches!(
                        io::Error::last_os_error()
                            .raw_os_error()
                            .map(|code| code as u32),
                        Some(ERROR_IO_INCOMPLETE | ERROR_IO_PENDING)
                    )
                {
                    std::process::abort();
                }
            }
        }
    }
}

fn operation(
    pipe: &impl AsRawHandle,
    check: &dyn Fn() -> io::Result<()>,
    submit: impl FnOnce(HANDLE, *mut OVERLAPPED) -> i32,
    already_connected: bool,
    connect_ready: Option<&Cell<Option<Instant>>>,
    terminal: bool,
) -> io::Result<usize> {
    check()?;
    let event = event()?;
    let overlapped = UnsafeCell::new(OVERLAPPED {
        hEvent: event.as_raw_handle(),
        ..OVERLAPPED::default()
    });
    let mut op = Operation {
        handle: pipe.as_raw_handle(),
        event: &event,
        overlapped: &overlapped,
        pending: false,
    };
    // The only submitters call one Win32 API directly. No user predicate
    // executes between submission and setting the drop guard's pending bit.
    let pending = overlapped.get();
    if submit(op.handle, pending) == 0 {
        match io::Error::last_os_error()
            .raw_os_error()
            .map(|code| code as u32)
        {
            Some(ERROR_PIPE_CONNECTED) if already_connected => {
                if let Some(ready) = connect_ready {
                    ready.set(Some(Instant::now()));
                }
                return Ok(0);
            }
            Some(ERROR_IO_PENDING) => op.pending = true,
            _ => return Err(refused()),
        }
    } else if let Some(ready) = connect_ready {
        ready.set(Some(Instant::now()));
    }
    if op.pending {
        loop {
            let ready = unsafe { WaitForSingleObject(op.event.as_raw_handle(), IO_CHECK_MS) };
            // The launcher observed readiness here, not when the client
            // opened. Observe before, and do not move, the existing check.
            if ready == WAIT_OBJECT_0
                && let Some(seen) = connect_ready
            {
                seen.set(Some(Instant::now()));
            }
            if !terminal {
                check()?;
            } else if ready == WAIT_TIMEOUT
                && let Err(error) = check()
            {
                // The write may have completed after WAIT_TIMEOUT but
                // before Main's close reached the check. Reconcile only
                // an already signalled event, then require kernel success.
                if unsafe { WaitForSingleObject(op.event.as_raw_handle(), 0) } != WAIT_OBJECT_0 {
                    return Err(error);
                }
                break;
            }
            match ready {
                WAIT_OBJECT_0 => break,
                WAIT_TIMEOUT => {}
                _ => return Err(refused()),
            }
        }
    }
    let mut count = 0;
    // Windows async ReadFile and WriteFile use a null immediate count. The
    // exact completion is the only authority even for an immediate result.
    if unsafe { GetOverlappedResult(op.handle, pending, &mut count, 0) } == 0 {
        return Err(refused());
    }
    op.pending = false;
    if !terminal {
        check()?;
    }
    Ok(count as usize)
}

pub(super) fn connect_opened_client(server: &OwnedHandle) -> io::Result<()> {
    // The local client was already opened, so ERROR_PIPE_CONNECTED is
    // expected. If the kernel still schedules the connect, bound it as well.
    let deadline = Instant::now() + Duration::from_secs(1);
    operation(
        server,
        &|| {
            (Instant::now() < deadline)
                .then_some(())
                .ok_or_else(refused)
        },
        |handle, overlap| unsafe { ConnectNamedPipe(handle, overlap) },
        true,
        None,
        false,
    )?;
    Ok(())
}

pub(super) fn connect(
    server: &impl AsRawHandle,
    check: &dyn Fn() -> io::Result<()>,
    ready: Option<&Cell<Option<Instant>>>,
) -> io::Result<()> {
    operation(
        server,
        check,
        |handle, overlap| unsafe { ConnectNamedPipe(handle, overlap) },
        true,
        ready,
        false,
    )?;
    // ERROR_PIPE_CONNECTED may be returned before an overlapped request
    // existed. Do not bypass the current process/deadline check in that case.
    check()
}

pub(super) fn read(
    file: &File,
    bytes: &mut [u8],
    check: &dyn Fn() -> io::Result<()>,
) -> io::Result<usize> {
    let length = bytes.len().min(IO_CHUNK) as u32;
    let count = operation(
        file,
        check,
        |handle, overlap| unsafe {
            ReadFile(handle, bytes.as_mut_ptr(), length, null_mut(), overlap)
        },
        false,
        None,
        false,
    )?;
    (count > 0 && count <= length as usize)
        .then_some(count)
        .ok_or_else(refused)
}

pub(super) fn write(
    file: &File,
    mut bytes: &[u8],
    check: &dyn Fn() -> io::Result<()>,
) -> io::Result<()> {
    while !bytes.is_empty() {
        let length = bytes.len().min(IO_CHUNK) as u32;
        let count = operation(
            file,
            check,
            |handle, overlap| unsafe {
                WriteFile(handle, bytes.as_ptr(), length, null_mut(), overlap)
            },
            false,
            None,
            false,
        )?;
        if count == 0 || count > length as usize {
            return Err(refused());
        }
        bytes = &bytes[count..];
    }
    Ok(())
}

// Only the stock Portable terminal ACK may finish even if Main consumes it
// and closes its endpoint before the launcher observes native completion.
// Keep the live, empty-stream check before submission and while pending.
// There is exactly one bounded write; a partial, failed or late completion
// never commits an intent. The caller still needs the original process exit,
// broken (unbuffered) output pipe and all package/profile checks.
#[cfg(all(
    not(feature = "native-portable-main"),
    any(feature = "portable-clipboard-turn", test)
))]
pub(super) fn write_terminal_ack(
    file: &File,
    bytes: &[u8],
    deadline: Instant,
    check: &dyn Fn() -> io::Result<()>,
) -> io::Result<()> {
    if bytes.is_empty() || bytes.len() > IO_CHUNK || Instant::now() >= deadline {
        return Err(refused());
    }
    let count = operation(
        file,
        check,
        |handle, overlap| unsafe {
            WriteFile(
                handle,
                bytes.as_ptr(),
                bytes.len() as u32,
                null_mut(),
                overlap,
            )
        },
        false,
        None,
        true,
    )?;
    (count == bytes.len() && Instant::now() < deadline)
        .then_some(())
        .ok_or_else(refused)
}
