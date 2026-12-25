//! Exact Electron process and directional pipes. No generic command, after
//! effect approval, or Observe RPC is implemented by this bootstrap module.
use super::{
    image::{PinnedImage, ReconcileFailure},
    refused,
};
use crate::StartMode;
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Write},
    mem::{size_of, size_of_val, zeroed},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{
        CompareObjectHandles, DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_PIPE_CONNECTED, HANDLE,
        INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Security::{
        Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
        SECURITY_ATTRIBUTES,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, PIPE_ACCESS_INBOUND,
        PIPE_ACCESS_OUTBOUND,
    },
    System::{
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeServerProcessId,
            PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
        },
        Threading::{
            CREATE_SUSPENDED, CreateProcessW, DeleteProcThreadAttributeList,
            EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetExitCodeProcess, GetProcessId,
            INFINITE, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, ResumeThread,
            STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute,
            WaitForSingleObject,
        },
    },
};
const PATH_LIMIT: usize = 32_768;
const PIPE_BYTES: u32 = 4096;

fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(refused());
    }
    // SAFETY: a successful handle-returning call transfers ownership exactly once.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}
fn duplicate_peer_handle(peer: &OwnedHandle, source: HANDLE) -> io::Result<OwnedHandle> {
    let mut observed = null_mut();
    // SAFETY: Windows validates both process/handle table entries. The
    // resulting non-inheritable duplicate belongs only to this observer.
    if unsafe {
        DuplicateHandle(
            peer.as_raw_handle(),
            source,
            GetCurrentProcess(),
            &mut observed,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    } == 0
    {
        return Err(refused());
    }
    owned(observed)
}

fn verify_pipe_endpoint(
    peer: &OwnedHandle,
    inherited_value: HANDLE,
    expected: &OwnedHandle,
) -> io::Result<()> {
    let observed = duplicate_peer_handle(peer, inherited_value)?;
    let mut server_pid = 0;
    // SAFETY: both pipe endpoints are live handles. Compare kernel objects,
    // not numbers supplied by JavaScript, client-PID on a parent-opened pipe,
    // or bare peer PID. This does not grant a runtime action or let Node infer
    // the launcher identity from the diagnostic frame.
    let matches = unsafe {
        CompareObjectHandles(observed.as_raw_handle(), expected.as_raw_handle()) != 0
            && GetNamedPipeServerProcessId(observed.as_raw_handle(), &mut server_pid) != 0
            && server_pid == std::process::id()
    };
    if !matches {
        return Err(refused());
    }
    Ok(())
}

fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut value: Vec<u16> = value.encode_wide().collect();
    if value.len() >= PATH_LIMIT || value.contains(&0) {
        return Err(refused());
    }
    value.push(0);
    Ok(value)
}
fn private_nonce() -> io::Result<String> {
    let mut bytes = [0_u8; 16];
    // SAFETY: the OS writes into the local buffer and uses the installed system RNG.
    if unsafe {
        BCryptGenRandom(
            null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    } != 0
    {
        return Err(refused());
    }
    Ok(bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(""))
}

fn inherited() -> SECURITY_ATTRIBUTES {
    SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 1,
    }
}

fn pipe(name: &str, parent_reads: bool) -> io::Result<(File, OwnedHandle)> {
    let name = wide(OsStr::new(name))?;
    let dir = if parent_reads {
        PIPE_ACCESS_INBOUND
    } else {
        PIPE_ACCESS_OUTBOUND
    };
    let access = if parent_reads {
        FILE_GENERIC_WRITE
    } else {
        FILE_GENERIC_READ
    };
    // SAFETY: both endpoints are opened here in Tauri; only the listed child
    // endpoint is inheritable. First-instance and remote denial are explicit.
    unsafe {
        let server = owned(CreateNamedPipeW(
            name.as_ptr(),
            dir | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            PIPE_BYTES,
            PIPE_BYTES,
            0,
            null(),
        ))?;
        let client = owned(CreateFileW(
            name.as_ptr(),
            access,
            0,
            &inherited(),
            OPEN_EXISTING,
            0,
            null_mut(),
        ))?;
        if ConnectNamedPipe(server.as_raw_handle(), null_mut()) == 0
            && io::Error::last_os_error().raw_os_error() != Some(ERROR_PIPE_CONNECTED as i32)
        {
            return Err(refused());
        }
        Ok((File::from(server), client))
    }
}

struct Attributes {
    ptr: LPPROC_THREAD_ATTRIBUTE_LIST,
    _storage: Vec<usize>,
}
impl Attributes {
    fn new() -> io::Result<Self> {
        let mut size = 0;
        // SAFETY: first call asks Win32 how much aligned storage it needs.
        unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
        if size == 0 || size > 4096 {
            return Err(refused());
        }
        let mut storage = vec![0_usize; size.div_ceil(size_of::<usize>())];
        let ptr: LPPROC_THREAD_ATTRIBUTE_LIST = storage.as_mut_ptr().cast();
        if unsafe { InitializeProcThreadAttributeList(ptr, 1, 0, &mut size) } == 0 {
            return Err(refused());
        }
        Ok(Self {
            ptr,
            _storage: storage,
        })
    }

    fn put<T>(&self, which: usize, value: &T) -> io::Result<()> {
        // SAFETY: callers keep the attribute value and list alive through CreateProcessW.
        if unsafe {
            UpdateProcThreadAttribute(
                self.ptr,
                0,
                which,
                (value as *const T).cast(),
                size_of_val(value),
                null_mut(),
                null_mut(),
            )
        } == 0
        {
            return Err(refused());
        }
        Ok(())
    }
}
impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: only a successfully initialized live list reaches here.
        unsafe { DeleteProcThreadAttributeList(self.ptr) };
    }
}

enum SuspendedImageFailure {
    NotPending,
    Reconcile(ReconcileFailure),
}

impl SuspendedImageFailure {
    fn into_io(self) -> io::Error {
        match self {
            Self::NotPending => refused(),
            Self::Reconcile(failure) => failure.into_io(),
        }
    }
}

pub(super) struct Child {
    process: OwnedHandle,
    thread: Option<OwnedHandle>,
    child_id: u32,
    stdin: File,
    stdout: Option<File>,
    complete: bool,
}

impl Child {
    pub(super) fn suspended(image: &PinnedImage, root: &Path, mode: StartMode) -> io::Result<Self> {
        let arguments = mode.argument();
        let nonce = private_nonce()?;
        let (write, child_in) = pipe(&format!(r"\\.\pipe\RelAiDesktop-{nonce}-in"), false)?;
        let (read, child_out) = pipe(&format!(r"\\.\pipe\RelAiDesktop-{nonce}-out"), true)?;
        let nul = wide(OsStr::new(r"\\.\NUL"))?;
        let app = wide(image.path.as_os_str())?;
        let cwd = wide(root.as_os_str())?;
        let mut command = Vec::new();
        // The quoted executable contains no literal quote (Windows rejects it
        // in a normal file name), and the option/role tokens are not user data.
        if app.contains(&u16::from(b'"')) {
            return Err(refused());
        }
        command.push(u16::from(b'"'));
        command.extend_from_slice(&app[..app.len() - 1]);
        command.push(u16::from(b'"'));
        if !arguments.is_empty() {
            command.push(u16::from(b' '));
            command.extend(arguments.encode_utf16());
        }
        command.push(0);
        // SAFETY: only the explicit inherited standard handle list crosses CreateProcessW.
        unsafe {
            let ignored = owned(CreateFileW(
                nul.as_ptr(),
                FILE_GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                &inherited(),
                OPEN_EXISTING,
                0,
                null_mut(),
            ))?;
            let attrs = Attributes::new()?;
            let handles = [
                child_in.as_raw_handle(),
                child_out.as_raw_handle(),
                ignored.as_raw_handle(),
            ];
            attrs.put(PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize, &handles)?;
            let mut si: STARTUPINFOEXW = zeroed();
            si.lpAttributeList = attrs.ptr;
            si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            si.StartupInfo.hStdInput = handles[0];
            si.StartupInfo.hStdOutput = handles[1];
            si.StartupInfo.hStdError = handles[2];
            let mut pi: PROCESS_INFORMATION = zeroed();
            if CreateProcessW(
                app.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                1,
                CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT,
                null(),
                cwd.as_ptr(),
                &si.StartupInfo,
                &mut pi,
            ) == 0
            {
                return Err(refused());
            }
            let process = owned(pi.hProcess)?;
            let thread = match owned(pi.hThread) {
                Ok(thread) => thread,
                Err(error) => {
                    TerminateProcess(process.as_raw_handle(), 78);
                    return Err(error);
                }
            };
            let child = Self {
                process,
                thread: Some(thread),
                child_id: pi.dwProcessId,
                stdin: write,
                stdout: Some(read),
                complete: false,
            };
            // Each child handle was inherited by the still-suspended exact
            // process at the same handle value. Reopen it from that process's
            // table and prove both endpoints are our originals before
            // dropping the parent's inheritable copies of the child ends.
            if GetProcessId(child.process.as_raw_handle()) != child.child_id {
                return Err(refused());
            }
            verify_pipe_endpoint(&child.process, handles[0], &child_in)?;
            verify_pipe_endpoint(&child.process, handles[1], &child_out)?;
            Ok(child)
        }
    }

    pub(super) fn verify_image(&self, image: &PinnedImage) -> io::Result<()> {
        self.check_suspended_image(image)
            .map_err(SuspendedImageFailure::into_io)
    }

    fn check_suspended_image(&self, image: &PinnedImage) -> Result<(), SuspendedImageFailure> {
        // SAFETY: the PID and process come from our still-held kernel launch.
        if self.child_id == 0
            || unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) } != WAIT_TIMEOUT
        {
            return Err(SuspendedImageFailure::NotPending);
        }
        image
            .reconcile(&self.process)
            .map_err(SuspendedImageFailure::Reconcile)
    }

    pub(super) fn resume(mut self) -> io::Result<Self> {
        let thread = self.thread.take().ok_or_else(refused)?;
        // SAFETY: only the exact suspended thread returned by our launch.
        if unsafe { ResumeThread(thread.as_raw_handle()) } != 1 {
            return Err(refused());
        }
        Ok(self)
    }

    pub(super) fn offer_startup_custody(&mut self) -> io::Result<()> {
        // A single bounded diagnostic, not authorization. No additional
        // stdout is trusted and the Observe carrier is deliberately inactive.
        writeln!(
            self.stdin,
            "{{\"version\":1,\"installedBootstrap\":{{\"role\":\"windows-installed-electron\",\"electronPid\":{}}}}}",
            self.child_id
        )
    }

    pub(super) fn discard_inactive_stdout(&mut self) -> io::Result<()> {
        let mut stdout = self.stdout.take().ok_or_else(refused)?;
        std::thread::Builder::new()
            .name("installed-electron-inactive-pipe".into())
            .spawn(move || {
                // While no broker is active, drain without parsing, retaining, or
                // publishing child bytes. The process exit closes any orphan pipe.
                let _ = io::copy(&mut stdout, &mut io::sink());
            })?;
        Ok(())
    }

    pub(super) fn wait(mut self) -> io::Result<u32> {
        let mut status = 0;
        // SAFETY: the exact owned process is retained until its observed exit.
        if unsafe { WaitForSingleObject(self.process.as_raw_handle(), INFINITE) } != WAIT_OBJECT_0
            || unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut status) } == 0
        {
            return Err(refused());
        }
        self.complete = true;
        Ok(status)
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        if !self.complete {
            // Launch failure never leaves an authorized suspended orphan.
            // Do not use a kill-on-close Job for the whole application: its
            // updater intentionally launches a separate, continuing process.
            unsafe {
                TerminateProcess(self.process.as_raw_handle(), 78);
                WaitForSingleObject(self.process.as_raw_handle(), 1000);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ExpectedImage;
    use relai_config_domain::PinnedWindowsDirectory;
    use std::{fs::OpenOptions, io::Read, os::windows::fs::OpenOptionsExt, path::PathBuf};
    use windows_sys::Win32::{
        Foundation::{ERROR_BROKEN_PIPE, ERROR_SHARING_VIOLATION},
        Storage::FileSystem::{DELETE, FILE_SHARE_DELETE, FILE_WRITE_DATA},
        System::Pipes::PeekNamedPipe,
    };

    #[derive(Clone, Copy)]
    enum InertStage {
        FixtureRoot,
        CompiledPin,
        ArchiveDirectory,
        WrongPinAccepted,
        ImagePin,
        SuspendedLaunch,
        ImageNotPending,
        ImageNamedIdentity,
        ImageKernelQuery,
        ImageNativeEncoding,
        ImageNativeName,
        ImageOpenedSpelling,
        WritePin,
        DeletePin,
        Resume,
        ExitWait,
        ExitQuery,
        ExitStatus,
        PipePeek,
        PipeStillOpen,
        PipeLimit,
        PipeRead,
        HelpOutput,
        FinalImage,
    }

    impl InertStage {
        fn code(self) -> &'static str {
            match self {
                Self::FixtureRoot => "fixture-root",
                Self::CompiledPin => "compiled-pin",
                Self::ArchiveDirectory => "archive-directory",
                Self::WrongPinAccepted => "wrong-pin-accepted",
                Self::ImagePin => "image-pin",
                Self::SuspendedLaunch => "suspended-launch",
                Self::ImageNotPending => "image-not-pending",
                Self::ImageNamedIdentity => "image-named-identity",
                Self::ImageKernelQuery => "image-kernel-query",
                Self::ImageNativeEncoding => "image-native-encoding",
                Self::ImageNativeName => "image-native-name",
                Self::ImageOpenedSpelling => "image-opened-spelling",
                Self::WritePin => "write-pin",
                Self::DeletePin => "delete-pin",
                Self::Resume => "resume",
                Self::ExitWait => "exit-wait",
                Self::ExitQuery => "exit-query",
                Self::ExitStatus => "exit-status",
                Self::PipePeek => "pipe-peek",
                Self::PipeStillOpen => "pipe-still-open",
                Self::PipeLimit => "pipe-limit",
                Self::PipeRead => "pipe-read",
                Self::HelpOutput => "help-output",
                Self::FinalImage => "final-image",
            }
        }
    }

    // With the exact inert root already signalled, fail if another writer
    // still owns stdout. Peek bounds every read and does not wait for EOF.
    fn drained_help_pipe(stdout: &mut File) -> Result<Vec<u8>, InertStage> {
        let mut output = Vec::new();
        loop {
            let mut n = 0;
            // SAFETY: stdout is owned by this sole reader; only a byte count is requested.
            let ok = unsafe {
                PeekNamedPipe(
                    stdout.as_raw_handle(),
                    null_mut(),
                    0,
                    null_mut(),
                    &mut n,
                    null_mut(),
                )
            };
            if ok == 0 {
                return match io::Error::last_os_error().raw_os_error() {
                    Some(code) if code == ERROR_BROKEN_PIPE as i32 => Ok(output),
                    _ => Err(InertStage::PipePeek),
                };
            }
            if n == 0 {
                return Err(InertStage::PipeStillOpen);
            }
            let end = output
                .len()
                .checked_add(n as usize)
                .filter(|end| *end <= PIPE_BYTES as usize)
                .ok_or(InertStage::PipeLimit)?;
            let start = output.len();
            output.resize(end, 0);
            stdout
                .read_exact(&mut output[start..])
                .map_err(|_| InertStage::PipeRead)?;
        }
    }

    fn prove_archived_inert_backend() -> Result<(), InertStage> {
        let root = PathBuf::from(
            std::env::var_os("RELAI_WINDOWS_BOOTSTRAP_TEST_ROOT").ok_or(InertStage::FixtureRoot)?,
        );
        let directory = root.join(super::super::BACKEND_DIR);
        let backend = directory.join(super::super::BACKEND);
        let expected = ExpectedImage::compiled_backend().ok_or(InertStage::CompiledPin)?;
        PinnedWindowsDirectory::with_named_directory(&directory, || {
            let wrong = ExpectedImage {
                version: expected.version,
                bytes: expected.bytes,
                sha256: "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
            };
            if PinnedImage::open(&backend, &wrong).is_ok() {
                return Err(InertStage::WrongPinAccepted);
            }
            let image = PinnedImage::open(&backend, &expected).map_err(|_| InertStage::ImagePin)?;
            let mut child = Child::suspended(&image, &root, StartMode::InertBackendHelp)
                .map_err(|_| InertStage::SuspendedLaunch)?;
            child
                .check_suspended_image(&image)
                .map_err(|failure| match failure {
                    SuspendedImageFailure::NotPending => InertStage::ImageNotPending,
                    SuspendedImageFailure::Reconcile(failure) => match failure {
                        ReconcileFailure::NamedIdentity(_) => InertStage::ImageNamedIdentity,
                        ReconcileFailure::KernelQuery => InertStage::ImageKernelQuery,
                        ReconcileFailure::NativeEncoding => InertStage::ImageNativeEncoding,
                        ReconcileFailure::NativeName => InertStage::ImageNativeName,
                        ReconcileFailure::OpenedSpelling => InertStage::ImageOpenedSpelling,
                    },
                })?;
            for (denied, failed) in [
                (FILE_WRITE_DATA, InertStage::WritePin),
                (DELETE, InertStage::DeletePin),
            ] {
                let result = OpenOptions::new()
                    .access_mode(denied)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                    .open(&backend);
                if result.err().and_then(|error| error.raw_os_error())
                    != Some(ERROR_SHARING_VIOLATION as i32)
                {
                    return Err(failed);
                }
            }
            child = child.resume().map_err(|_| InertStage::Resume)?;
            let mut status = u32::MAX;
            // SAFETY: both calls use the still-owned, independently reconciled child handle.
            unsafe {
                if WaitForSingleObject(child.process.as_raw_handle(), 5000) != WAIT_OBJECT_0 {
                    return Err(InertStage::ExitWait);
                }
                if GetExitCodeProcess(child.process.as_raw_handle(), &mut status) == 0 {
                    return Err(InertStage::ExitQuery);
                }
            }
            if status != 0 {
                return Err(InertStage::ExitStatus);
            }
            let output = drained_help_pipe(child.stdout.as_mut().ok_or(InertStage::PipeRead)?)?;
            if !output.starts_with(b"relai-mcp --stdio --config <absolute-config>") {
                return Err(InertStage::HelpOutput);
            }
            image.verify_named().map_err(|_| InertStage::FinalImage)?;
            child.complete = true;
            Ok(())
        })
        .map_err(|_| InertStage::ArchiveDirectory)?
    }

    // Driven only by the existing private NSIS package stage. It supplies
    // the same independently measured pins compiled into the launcher.
    #[test]
    #[ignore = "requires the measured backend from the private Windows package stage"]
    fn pins_measured_inert_backend_through_process_and_pipe_drain() {
        if let Err(stage) = prove_archived_inert_backend() {
            // libtest prints this fixed line for the failed test. Never print
            // child bytes, paths, Windows error details, or package inputs.
            panic!("RELAI_WINDOWS_INERT_BACKEND_FAILURE={}", stage.code());
        }
    }

    #[test]
    fn peer_proof_compares_kernel_pipe_endpoints_not_handle_numbers() {
        let nonce = private_nonce().unwrap();
        let (_read, first) = pipe(&format!(r"\\.\pipe\RelAiPeerTest-{nonce}-first"), true).unwrap();
        let (_write, second) =
            pipe(&format!(r"\\.\pipe\RelAiPeerTest-{nonce}-second"), false).unwrap();
        let mut self_handle = null_mut();
        // SAFETY: turn our actual pseudo handle into one real owned handle,
        // solely within this test. Never touch another process.
        unsafe {
            let current = GetCurrentProcess();
            assert_ne!(
                DuplicateHandle(
                    current,
                    current,
                    current,
                    &mut self_handle,
                    0,
                    0,
                    DUPLICATE_SAME_ACCESS,
                ),
                0
            );
        }
        let me = owned(self_handle).unwrap();
        let duplicate = duplicate_peer_handle(&me, first.as_raw_handle()).unwrap();
        assert_ne!(duplicate.as_raw_handle(), first.as_raw_handle());
        assert!(verify_pipe_endpoint(&me, duplicate.as_raw_handle(), &first).is_ok());
        assert!(verify_pipe_endpoint(&me, duplicate.as_raw_handle(), &second).is_err());
        assert!(verify_pipe_endpoint(&me, INVALID_HANDLE_VALUE, &first).is_err());
    }
}
