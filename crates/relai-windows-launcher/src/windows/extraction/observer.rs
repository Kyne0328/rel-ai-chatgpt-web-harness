//! Private observation of the already completed turn. NSIS ExecWait does
//! not inherit stderr. Never accept input from the verifier, never retry or
//! wait, and never change admission or delivery because observation failed.
use super::{live_parent, portable};
use std::{
    env,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{GENERIC_WRITE, INVALID_HANDLE_VALUE, WAIT_TIMEOUT},
    Storage::FileSystem::{
        CreateFileW, FILE_READ_ATTRIBUTES, FILE_TYPE_PIPE, GetFileType, OPEN_EXISTING,
        SECURITY_ANONYMOUS, SECURITY_SQOS_PRESENT, WriteFile,
    },
    System::{
        Pipes::{
            GetNamedPipeInfo, GetNamedPipeServerProcessId, PIPE_NOWAIT, PIPE_SERVER_END,
            PIPE_TYPE_MESSAGE, SetNamedPipeHandleState,
        },
        Threading::{GetProcessId, WaitForSingleObject},
    },
};

struct Sink {
    pipe: OwnedHandle,
    server: OwnedHandle,
}

impl Sink {
    fn current(&self) -> bool {
        let mut id = 0;
        // SAFETY: both original handles are retained. No PID from argv,
        // the environment, or the Clipboard caller is used here.
        unsafe {
            GetNamedPipeServerProcessId(self.pipe.as_raw_handle(), &mut id) != 0
                && id != 0
                && GetProcessId(self.server.as_raw_handle()) == id
                && WaitForSingleObject(self.server.as_raw_handle(), 0) == WAIT_TIMEOUT
        }
    }

    fn open(wrapper: &OwnedHandle) -> Option<Self> {
        let name = portable::observer_path(
            &env::var("REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH").ok()?,
            &env::var("REL_AI_ACCEPTANCE_PORTABLE_OBSERVER_NONCE").ok()?,
        )?;
        let server = live_parent(wrapper.as_raw_handle()).ok()?;
        let path: Vec<_> = name.encode_utf16().chain([0]).collect();
        // SAFETY: a single local fixed-prefix name, no inheritance, no
        // impersonation, no read-data access. FILE_READ_ATTRIBUTES is needed
        // by GetNamedPipeInfo on a write-only handle. No WaitNamedPipe.
        unsafe {
            let raw = CreateFileW(
                path.as_ptr(),
                GENERIC_WRITE | FILE_READ_ATTRIBUTES,
                0,
                null(),
                OPEN_EXISTING,
                SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS,
                null_mut(),
            );
            if raw == INVALID_HANDLE_VALUE || raw.is_null() {
                return None;
            }
            let sink = Self {
                pipe: OwnedHandle::from_raw_handle(raw),
                server,
            };
            let mut flags = 0;
            let mut instances = 0;
            if GetFileType(raw) != FILE_TYPE_PIPE
                || GetNamedPipeInfo(raw, &mut flags, null_mut(), null_mut(), &mut instances) == 0
                || flags & (PIPE_SERVER_END | PIPE_TYPE_MESSAGE) != 0
                || instances != 1
                || !sink.current()
                || SetNamedPipeHandleState(raw, &PIPE_NOWAIT, null(), null()) == 0
            {
                return None;
            }
            Some(sink)
        }
    }

    fn emit(&self, line: &[u8]) -> bool {
        if line.len() > 1024 || !self.current() {
            return false;
        }
        let mut n = 0;
        // SAFETY: one synchronous PIPE_NOWAIT attempt on our sole writer.
        // Partial writes permanently retire this observer; there is no flush.
        unsafe {
            WriteFile(
                self.pipe.as_raw_handle(),
                line.as_ptr(),
                line.len() as u32,
                &mut n,
                null_mut(),
            ) != 0
                && n as usize == line.len()
        }
    }
}

pub(in crate::windows) struct Observer(Option<Sink>);

impl Observer {
    pub(super) fn open(wrapper: &OwnedHandle) -> Self {
        Self(Sink::open(wrapper))
    }

    pub(in crate::windows) fn emit(&mut self, line: &[u8]) {
        if let Some(sink) = &self.0
            && !sink.emit(line)
        {
            self.0 = None;
        }
    }
}
