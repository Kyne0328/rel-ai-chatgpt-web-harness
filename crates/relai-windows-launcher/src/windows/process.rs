//! Exact Electron process and directional pipes. No generic command, after
//! effect approval, or Observe RPC is implemented by this bootstrap module.
use super::{
    image::{PinnedImage, ReconcileFailure},
    refused,
};
#[cfg(any(test, not(feature = "portable-clipboard-turn")))]
use crate::StartMode;
#[cfg(not(feature = "clipboard-launcher-turn"))]
use std::io::Write;
use std::{
    ffi::OsStr,
    fs::File,
    io,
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
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_GENERIC_READ,
        FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        PIPE_ACCESS_INBOUND, PIPE_ACCESS_OUTBOUND,
    },
    System::{
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeServerProcessId,
            PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
        },
        Threading::{
            CREATE_NO_WINDOW, CREATE_SUSPENDED, CreateProcessW, DeleteProcThreadAttributeList,
            EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetExitCodeProcess, GetProcessId,
            INFINITE, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, ResumeThread,
            STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute,
            WaitForSingleObject,
        },
    },
};
#[cfg(feature = "clipboard-launcher-turn")]
mod clipboard;
#[cfg(feature = "clipboard-launcher-turn")]
mod main_broker;
#[cfg(feature = "clipboard-launcher-turn")]
mod overlapped;
#[cfg(all(
    feature = "clipboard-launcher-turn",
    not(feature = "portable-clipboard-turn")
))]
pub(super) use main_broker::ClipboardRefusalStage;
#[cfg(all(
    feature = "clipboard-launcher-turn",
    not(feature = "native-portable-main")
))]
use main_broker::ElectronClaimPipe;
#[cfg(feature = "clipboard-launcher-turn")]
use main_broker::MainGeneration;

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

#[cfg(feature = "clipboard-launcher-turn")]
pub(super) fn owned_current_process() -> io::Result<OwnedHandle> {
    let mut process = null_mut();
    if unsafe {
        let current = GetCurrentProcess();
        DuplicateHandle(
            current,
            current,
            current,
            &mut process,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    } == 0
    {
        return Err(refused());
    }
    owned(process)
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

fn pipe(name: &str, parent_reads: bool, asynchronous: bool) -> io::Result<(File, OwnedHandle)> {
    pipe_endpoints(name, parent_reads, asynchronous, 0)
}

fn electron_main_inlet(name: &str) -> io::Result<(File, OwnedHandle)> {
    // Main's libuv reads while the launcher rechecks its same inherited
    // file object. Synchronous client I/O serializes the server-PID
    // query behind the very read that is waiting for launcher acceptance.
    // Open the original read-only client overlapped, not a new endpoint.
    pipe_endpoints(name, false, true, FILE_FLAG_OVERLAPPED)
}

fn pipe_endpoints(
    name: &str,
    parent_reads: bool,
    asynchronous: bool,
    client_flags: u32,
) -> io::Result<(File, OwnedHandle)> {
    let name = wide(OsStr::new(name))?;
    let dir = if parent_reads {
        PIPE_ACCESS_INBOUND
    } else {
        PIPE_ACCESS_OUTBOUND
    };
    let access = if parent_reads {
        // A worker must attest its write-only client pipe with GetNamedPipeInfo.
        // The extra bit grants metadata access, never read-data access.
        FILE_GENERIC_WRITE
            | if asynchronous {
                FILE_READ_ATTRIBUTES
            } else {
                0
            }
    } else {
        FILE_GENERIC_READ
    };
    let mode = if asynchronous {
        FILE_FLAG_OVERLAPPED
    } else {
        0
    };
    // SAFETY: both endpoints are opened here by the launcher; only the listed child
    // endpoint is inheritable. First-instance and remote denial are explicit.
    unsafe {
        let server = owned(CreateNamedPipeW(
            name.as_ptr(),
            dir | FILE_FLAG_FIRST_PIPE_INSTANCE | mode,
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
            client_flags,
            null_mut(),
        ))?;
        #[cfg(feature = "clipboard-launcher-turn")]
        if asynchronous {
            overlapped::connect_opened_client(&server)?;
            return Ok((File::from(server), client));
        }
        if asynchronous
            || ConnectNamedPipe(server.as_raw_handle(), null_mut()) == 0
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
    fn new(count: u32) -> io::Result<Self> {
        let mut size = 0;
        // SAFETY: first call asks Win32 how much aligned storage it needs.
        unsafe { InitializeProcThreadAttributeList(null_mut(), count, 0, &mut size) };
        if size == 0 || size > 4096 {
            return Err(refused());
        }
        let mut storage = vec![0_usize; size.div_ceil(size_of::<usize>())];
        let ptr: LPPROC_THREAD_ATTRIBUTE_LIST = storage.as_mut_ptr().cast();
        if unsafe { InitializeProcThreadAttributeList(ptr, count, 0, &mut size) } == 0 {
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
    #[cfg(feature = "clipboard-launcher-turn")]
    main_generation: Option<MainGeneration>,
}

impl Child {
    #[cfg(any(test, not(feature = "clipboard-launcher-turn")))]
    pub(super) fn suspended(image: &PinnedImage, root: &Path, mode: StartMode) -> io::Result<Self> {
        Self::suspended_role(
            image,
            root,
            &mode.argument().encode_utf16().collect::<Vec<_>>(),
            None,
            false,
        )
    }

    #[cfg(feature = "portable-clipboard-turn")]
    pub(super) fn suspended_portable(
        image: &PinnedImage,
        root: &Path,
        arguments: &[u16],
    ) -> io::Result<Self> {
        Self::suspended_role(image, root, arguments, None, true)
    }

    #[cfg(all(
        feature = "clipboard-launcher-turn",
        not(feature = "portable-clipboard-turn")
    ))]
    pub(super) fn suspended_main(
        image: &PinnedImage,
        root: &Path,
        mode: StartMode,
    ) -> io::Result<Self> {
        Self::suspended_role(
            image,
            root,
            &mode.argument().encode_utf16().collect::<Vec<_>>(),
            None,
            true,
        )
    }

    #[cfg(feature = "clipboard-launcher-turn")]
    fn suspended_worker(
        image: &PinnedImage,
        root: &Path,
        argument: &'static str,
        job: &OwnedHandle,
    ) -> io::Result<Self> {
        Self::suspended_role(
            image,
            root,
            &argument.encode_utf16().collect::<Vec<_>>(),
            Some(job),
            false,
        )
    }

    fn suspended_role(
        image: &PinnedImage,
        root: &Path,
        arguments: &[u16],
        job: Option<&OwnedHandle>,
        retain_main: bool,
    ) -> io::Result<Self> {
        let nonce = private_nonce()?;
        let asynchronous = retain_main || job.is_some();
        let electron_main = cfg!(all(
            feature = "clipboard-launcher-turn",
            not(feature = "native-portable-main")
        )) && retain_main;
        let inlet = format!(r"\\.\pipe\RelAiDesktop-{nonce}-in");
        let (write, child_in) = if electron_main {
            electron_main_inlet(&inlet)?
        } else {
            pipe(&inlet, false, asynchronous)?
        };
        // Electron's ordinary stdout is not a protocol source. Workers, the
        // native Portable Main, and inert launch paths retain original stdio.
        let standard_out = if electron_main {
            None
        } else {
            Some(pipe(
                &format!(r"\\.\pipe\RelAiDesktop-{nonce}-out"),
                true,
                asynchronous,
            )?)
        };
        #[cfg(all(
            feature = "clipboard-launcher-turn",
            not(feature = "native-portable-main")
        ))]
        let claim_pipe = electron_main
            .then(|| ElectronClaimPipe::listen(nonce))
            .transpose()?;
        let nul = wide(OsStr::new(r"\\.\NUL"))?;
        let app = wide(image.launch_path()?.as_os_str())?;
        let cwd = wide(root.as_os_str())?;
        let mut command = Vec::new();
        // The quoted executable contains no literal quote (Windows rejects it
        // in a normal file name). Arguments are either fixed role tokens
        // or the separately quoted tail of the portable extractor.
        if app.contains(&u16::from(b'"')) {
            return Err(refused());
        }
        command.push(u16::from(b'"'));
        command.extend_from_slice(&app[..app.len() - 1]);
        command.push(u16::from(b'"'));
        if !arguments.is_empty() {
            command.push(u16::from(b' '));
            command.extend_from_slice(arguments);
        }
        if command.len() >= PATH_LIMIT - 1 || command.contains(&0) {
            return Err(refused());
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
            let standard_output = standard_out
                .as_ref()
                .map_or(ignored.as_raw_handle(), |(_, handle)| {
                    handle.as_raw_handle()
                });
            let main_handles = [child_in.as_raw_handle(), ignored.as_raw_handle()];
            let stdio_handles = [
                child_in.as_raw_handle(),
                standard_output,
                ignored.as_raw_handle(),
            ];
            let jobs = job.map(|handle| [handle.as_raw_handle()]);
            // The attribute list is declared last and destroyed before its
            // borrowed payload arrays or any of the live handles.
            let attrs = Attributes::new(if jobs.is_some() { 2 } else { 1 })?;
            if electron_main {
                attrs.put(PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize, &main_handles)?;
            } else {
                attrs.put(PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize, &stdio_handles)?;
            }
            if let Some(jobs) = &jobs {
                attrs.put(
                    windows_sys::Win32::System::Threading::PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
                    jobs,
                )?;
            }
            let mut si: STARTUPINFOEXW = zeroed();
            si.lpAttributeList = attrs.ptr;
            si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            si.StartupInfo.hStdInput = stdio_handles[0];
            si.StartupInfo.hStdOutput = stdio_handles[1];
            si.StartupInfo.hStdError = stdio_handles[2];
            let mut pi: PROCESS_INFORMATION = zeroed();
            let creation = CREATE_SUSPENDED
                | EXTENDED_STARTUPINFO_PRESENT
                | if job.is_some() { CREATE_NO_WINDOW } else { 0 };
            if CreateProcessW(
                app.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                1,
                creation,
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
            let (stdout, child_out) = match standard_out {
                Some((parent, client)) => (Some(parent), Some(client)),
                None => (None, None),
            };
            let child = Self {
                process,
                thread: Some(thread),
                child_id: pi.dwProcessId,
                stdin: write,
                stdout,
                complete: false,
                #[cfg(feature = "clipboard-launcher-turn")]
                main_generation: None,
            };
            // Each child handle was inherited by the still-suspended exact
            // process at the same handle value. Reopen it from that process's
            // table and prove both endpoints are our originals before
            // dropping the parent's inheritable copies of the child ends.
            if GetProcessId(child.process.as_raw_handle()) != child.child_id {
                return Err(refused());
            }
            verify_pipe_endpoint(&child.process, stdio_handles[0], &child_in)?;
            if let Some(output) = &child_out {
                verify_pipe_endpoint(&child.process, stdio_handles[1], output)?;
            }
            #[cfg(feature = "clipboard-launcher-turn")]
            if retain_main {
                let mut child = child;
                #[cfg(feature = "native-portable-main")]
                let output = child_out.ok_or_else(refused)?;
                #[cfg(not(feature = "native-portable-main"))]
                let output = claim_pipe.ok_or_else(refused)?;
                child.main_generation = Some(MainGeneration::retain(child_in, output)?);
                return Ok(child);
            }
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

    #[cfg(not(feature = "clipboard-launcher-turn"))]
    pub(super) fn offer_startup_custody(&mut self) -> io::Result<()> {
        // A single bounded diagnostic, not authorization. No additional
        // stdout is trusted and the Observe carrier is deliberately inactive.
        writeln!(
            self.stdin,
            "{{\"version\":1,\"installedBootstrap\":{{\"role\":\"windows-installed-electron\",\"electronPid\":{}}}}}",
            self.child_id
        )
    }

    #[cfg(not(feature = "clipboard-launcher-turn"))]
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

    #[cfg(all(
        feature = "portable-clipboard-turn",
        not(feature = "native-portable-main")
    ))]
    pub(super) fn retain_portable_main(&self) -> io::Result<OwnedHandle> {
        self.process.try_clone()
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
    use super::{super::registry::same_ordinal, *};
    use crate::ExpectedImage;
    use relai_config_domain::PinnedWindowsDirectory;
    use std::{
        ffi::OsString,
        fs::{self, OpenOptions},
        io::Read,
        os::windows::{
            ffi::OsStringExt,
            fs::{OpenOptionsExt, symlink_file},
        },
        path::PathBuf,
    };
    use windows_sys::Win32::{
        Foundation::{ERROR_BROKEN_PIPE, ERROR_PRIVILEGE_NOT_HELD, ERROR_SHARING_VIOLATION},
        Storage::FileSystem::{DELETE, FILE_SHARE_DELETE, FILE_WRITE_DATA, GetShortPathNameW},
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
        OtherImage,
        ShortArchiveImage,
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
                Self::OtherImage => "other-image",
                Self::ShortArchiveImage => "short-archive-image",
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

    fn current_process() -> io::Result<OwnedHandle> {
        let mut handle = null_mut();
        // SAFETY: duplicate our own current process pseudo handle. The
        // returned handle is real, private, and owns no other process.
        unsafe {
            let current = GetCurrentProcess();
            if DuplicateHandle(
                current,
                current,
                current,
                &mut handle,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            ) == 0
            {
                return Err(refused());
            }
        }
        owned(handle)
    }

    fn short_archive_path(path: &Path) -> Result<PathBuf, InertStage> {
        let name = wide(path.as_os_str()).map_err(|_| InertStage::ShortArchiveImage)?;
        let mut short = vec![0; PATH_LIMIT];
        // SAFETY: the input is NUL-terminated and output is writable.
        let count =
            unsafe { GetShortPathNameW(name.as_ptr(), short.as_mut_ptr(), short.len() as u32) }
                as usize;
        if count == 0 || count >= short.len() {
            return Err(InertStage::ShortArchiveImage);
        }
        // NTFS need not store an 8.3 alias for each component; Windows can
        // return the original spelling. The exact archive launch still runs.
        Ok(PathBuf::from(OsString::from_wide(&short[..count])))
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
            let launch = image.launch_path().map_err(|_| InertStage::ImagePin)?;
            let short = short_archive_path(launch)?;
            if !same_ordinal(short.as_os_str(), launch.as_os_str()) {
                let alias = PinnedImage::open(&short, &expected)
                    .map_err(|_| InertStage::ShortArchiveImage)?;
                let resolved = alias
                    .launch_path()
                    .map_err(|_| InertStage::ShortArchiveImage)?;
                // A distinct short spelling must collapse to this exact
                // image's normalized launch spelling, not be admitted as-is.
                if !alias.same_pinned_image(&image)
                    || !same_ordinal(resolved.as_os_str(), launch.as_os_str())
                {
                    return Err(InertStage::ShortArchiveImage);
                }
            }
            // A genuinely different kernel process image must still fail.
            let other = current_process().map_err(|_| InertStage::OtherImage)?;
            if !matches!(image.reconcile(&other), Err(ReconcileFailure::NativeName)) {
                return Err(InertStage::OtherImage);
            }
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
    fn refuses_linked_leaf_even_when_bytes_match_pin() {
        let root =
            std::env::temp_dir().join(format!("relai-image-pin-{}", private_nonce().unwrap()));
        fs::create_dir(&root).unwrap();
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = fs::remove_file(self.0.join("alias.exe"));
                let _ = fs::remove_file(self.0.join("hard.exe"));
                let _ = fs::remove_file(self.0.join("target.exe"));
                let _ = fs::remove_dir(&self.0);
            }
        }
        let root = Scratch(root);
        let target = root.0.join("target.exe");
        let alias = root.0.join("alias.exe");
        let hard = root.0.join("hard.exe");
        fs::write(&target, b"abc").unwrap();
        let expected = ExpectedImage {
            version: "0.1.0",
            bytes: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        };
        PinnedWindowsDirectory::with_named_directory(&root.0, || {
            assert!(
                PinnedImage::open(&target, &expected)
                    .unwrap()
                    .launch_path()
                    .is_ok()
            );
            fs::hard_link(&target, &hard).unwrap();
            assert!(PinnedImage::open(&hard, &expected).is_err());
            assert!(PinnedImage::open(&target, &expected).is_err());
            fs::remove_file(&hard).unwrap();

            // Exercise the stronger reparse negative when the host grants
            // symlink creation. Ordinary and hardlink checks are mandatory.
            match symlink_file(&target, &alias) {
                Ok(()) => assert!(PinnedImage::open(&alias, &expected).is_err()),
                Err(error) => {
                    assert_eq!(error.raw_os_error(), Some(ERROR_PRIVILEGE_NOT_HELD as i32))
                }
            }
        })
        .unwrap();
    }

    #[test]
    fn peer_proof_compares_kernel_pipe_endpoints_not_handle_numbers() {
        let nonce = private_nonce().unwrap();
        let (_read, first) = pipe(
            &format!(r"\\.\pipe\RelAiPeerTest-{nonce}-first"),
            true,
            false,
        )
        .unwrap();
        let (_write, second) = pipe(
            &format!(r"\\.\pipe\RelAiPeerTest-{nonce}-second"),
            false,
            false,
        )
        .unwrap();
        let me = current_process().unwrap();
        let duplicate = duplicate_peer_handle(&me, first.as_raw_handle()).unwrap();
        assert_ne!(duplicate.as_raw_handle(), first.as_raw_handle());
        assert!(verify_pipe_endpoint(&me, duplicate.as_raw_handle(), &first).is_ok());
        assert!(verify_pipe_endpoint(&me, duplicate.as_raw_handle(), &second).is_err());
        assert!(verify_pipe_endpoint(&me, INVALID_HANDLE_VALUE, &first).is_err());
    }
}
