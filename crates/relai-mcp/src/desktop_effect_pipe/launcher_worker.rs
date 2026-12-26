//! Clipboard-only endpoint for the measured Windows installer launcher.
//!
//! The launcher independently measures this exact PE and both inherited handle
//! objects before resume and owns the worker's kill-on-close Job. Here both
//! kernel pipe clients must identify the same live installed launcher image.
//! This is acyclic: the worker does not expect a launcher hash that would embed
//! the hash of this worker. It is not an integrity guarantee against arbitrary
//! modifications of an unsigned per-user installation.

use super::{NativeRequest, dispatch};
use relai_config_domain::{ConfigLocation, PinnedWindowsDirectory};
use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    io::{self, BufReader, Read, Write},
    mem::{size_of, zeroed},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{
        CompareObjectHandles, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, INVALID_HANDLE_VALUE,
        WAIT_TIMEOUT,
    },
    Globalization::{CSTR_EQUAL, CompareStringOrdinal},
    Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_NORMALIZED,
        FILE_SHARE_READ, FILE_STANDARD_INFO, FILE_TYPE_PIPE, FileStandardInfo,
        GetFileInformationByHandleEx, GetFileType, GetFinalPathNameByHandleW, VOLUME_NAME_NT,
    },
    System::{
        Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
        JobObjects::IsProcessInJob,
        Pipes::{
            GetNamedPipeInfo, GetNamedPipeServerProcessId, PIPE_SERVER_END, PIPE_TYPE_MESSAGE,
        },
        Threading::{
            GetCurrentProcess, GetProcessId, OpenProcess, PROCESS_NAME_NATIVE,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW,
            WaitForSingleObject,
        },
    },
};

#[cfg(feature = "desktop-native-portable-main")]
mod portable_main;
#[cfg(feature = "desktop-native-portable-main")]
pub use portable_main::NativePortableMain;

const LAUNCHER: &str = "Rel.AI MCP.exe";
const ISSUER_RECEIPT: &[u8] = b"RELAI_WINDOWS_CLIPBOARD_LAUNCHER_PROVENANCE=verified\n";
const PATH_LIMIT: usize = 32_768;
// 64 KiB of admitted text can expand to six JSON bytes per ASCII control
// character, plus the fixed frame envelope and workspace label.
const CLIPBOARD_REQUEST_LIMIT: u64 = 400 * 1024;

fn refused() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Windows clipboard owner unavailable.",
    )
}

fn package_root(executable: &Path) -> Option<&Path> {
    let mut parts = executable.ancestors();
    for leaf in [
        "relai-mcp.exe",
        "desktop-backend",
        "relai-native",
        "bin",
        "resources",
    ] {
        if parts.next()?.file_name()? != OsStr::new(leaf) {
            return None;
        }
    }
    let root = parts.next()?;
    root.is_absolute().then_some(root)
}

fn owned(raw: HANDLE) -> io::Result<OwnedHandle> {
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(refused());
    }
    // SAFETY: the two call sites transfer newly opened or duplicated handles.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

fn client_server_id(pipe: HANDLE) -> io::Result<u32> {
    if pipe.is_null() || pipe == INVALID_HANDLE_VALUE {
        return Err(refused());
    }
    let mut flags = 0;
    let mut pid = 0;
    // SAFETY: the standard handle remains open; Win32 initializes local outputs.
    if unsafe { GetNamedPipeInfo(pipe, &mut flags, null_mut(), null_mut(), null_mut()) } == 0
        || flags & (PIPE_SERVER_END | PIPE_TYPE_MESSAGE) != 0
        || unsafe { GetNamedPipeServerProcessId(pipe, &mut pid) } == 0
        || pid == 0
        || pid == std::process::id()
    {
        return Err(refused());
    }
    Ok(pid)
}

fn duplicate_stream(raw: HANDLE) -> io::Result<File> {
    let mut copy = null_mut();
    // SAFETY: duplicate just the specified process-owned handle, without inheritance.
    let me = unsafe { GetCurrentProcess() };
    if unsafe { DuplicateHandle(me, raw, me, &mut copy, 0, 0, DUPLICATE_SAME_ACCESS) } == 0 {
        return Err(refused());
    }
    Ok(File::from(owned(copy)?))
}

fn open_launcher(root: &Path, leaf: &str) -> io::Result<(File, Vec<u16>)> {
    let image = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(root.join(leaf))?;
    let metadata = image.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(refused());
    }
    // SAFETY: the type and storage length match the Win32 information class.
    let mut info: FILE_STANDARD_INFO = unsafe { zeroed() };
    if unsafe {
        GetFileInformationByHandleEx(
            image.as_raw_handle(),
            FileStandardInfo,
            (&raw mut info).cast(),
            size_of::<FILE_STANDARD_INFO>() as u32,
        )
    } == 0
        || info.NumberOfLinks != 1
    {
        return Err(refused());
    }
    let mut native = vec![0; PATH_LIMIT];
    // SAFETY: a held file, a bounded UTF-16 output buffer, and no returned pointers.
    let length = unsafe {
        GetFinalPathNameByHandleW(
            image.as_raw_handle(),
            native.as_mut_ptr(),
            native.len() as u32,
            VOLUME_NAME_NT | FILE_NAME_NORMALIZED,
        )
    } as usize;
    if length == 0 || length >= native.len() {
        return Err(refused());
    }
    native.truncate(length);
    if !String::from_utf16(&native).is_ok_and(|name| name.starts_with(r"\Device\HarddiskVolume")) {
        return Err(refused());
    }
    Ok((image, native))
}

fn live_launcher<const N: usize>(
    process: &OwnedHandle,
    expected: &[u16],
    pid: u32,
    pipes: [HANDLE; N],
) -> bool {
    let handle = process.as_raw_handle();
    // SAFETY: our owned exact process handle cannot be rebound to a reused PID.
    if unsafe { GetProcessId(handle) } != pid
        || unsafe { WaitForSingleObject(handle, 0) } != WAIT_TIMEOUT
        || pipes
            .into_iter()
            .any(|pipe| client_server_id(pipe).ok() != Some(pid))
    {
        return false;
    }
    let mut actual = vec![0; PATH_LIMIT];
    let mut length = actual.len() as u32;
    // SAFETY: actual is a bounded writable buffer, expected remains held.
    if unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_NATIVE,
            actual.as_mut_ptr(),
            &mut length,
        )
    } == 0
        || length == 0
        || length as usize >= actual.len()
    {
        return false;
    }
    // SAFETY: string lengths describe the two initialized UTF-16 slices.
    let matches = unsafe {
        CompareStringOrdinal(
            expected.as_ptr(),
            expected.len() as i32,
            actual.as_ptr(),
            length as i32,
            1,
        ) == CSTR_EQUAL
    };
    matches && unsafe { WaitForSingleObject(handle, 0) } == WAIT_TIMEOUT
}

struct LauncherPeer<const N: usize = 2> {
    _image: File,
    process: OwnedHandle,
    native: Vec<u16>,
    pid: u32,
    pipes: [HANDLE; N],
}

impl LauncherPeer<2> {
    fn open(root: &Path, leaf: &str) -> io::Result<Self> {
        // SAFETY: no process standard handles are changed or closed here.
        let pipes = unsafe {
            [
                GetStdHandle(STD_INPUT_HANDLE),
                GetStdHandle(STD_OUTPUT_HANDLE),
            ]
        };
        if same_object(pipes[0], pipes[1]) {
            return Err(refused());
        }
        Self::with_streams(root, leaf, pipes)
    }
}

impl<const N: usize> LauncherPeer<N> {
    fn with_streams(root: &Path, leaf: &str, pipes: [HANDLE; N]) -> io::Result<Self> {
        let pid = client_server_id(*pipes.first().ok_or_else(refused)?)?;
        if pipes[1..]
            .iter()
            .any(|&pipe| client_server_id(pipe).ok() != Some(pid))
        {
            return Err(refused());
        }
        let (image, native) = open_launcher(root, leaf)?;
        // SAFETY: query and wait only, with no process inheritance.
        let process = owned(unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            )
        })?;
        let peer = Self {
            _image: image,
            process,
            native,
            pid,
            pipes,
        };
        if !peer.current() {
            return Err(refused());
        }
        Ok(peer)
    }

    fn current(&self) -> bool {
        live_launcher(&self.process, &self.native, self.pid, self.pipes)
    }
}

fn same_object(a: HANDLE, b: HANDLE) -> bool {
    // SAFETY: both borrowers keep their verified standard/owned objects live.
    a == b || unsafe { CompareObjectHandles(a, b) != 0 }
}

fn with_launcher_package<T>(visit: impl FnOnce(&Path) -> io::Result<T>) -> io::Result<T> {
    let exe = std::env::current_exe()?;
    let root = package_root(&exe).ok_or_else(refused)?;
    let backend_dir = exe.parent().ok_or_else(refused)?;
    // Hold the installed package ancestry while deriving the peer.
    PinnedWindowsDirectory::with_named_directory(backend_dir, || visit(root))?
}

fn with_launcher_peer<T>(visit: impl FnOnce(LauncherPeer) -> io::Result<T>) -> io::Result<T> {
    with_launcher_package(|root| visit(LauncherPeer::open(root, LAUNCHER)?))
}

fn receipt_stream(diagnostic: HANDLE, pipes: &[HANDLE], launcher_pid: u32) -> io::Result<File> {
    if diagnostic.is_null()
        || diagnostic == INVALID_HANDLE_VALUE
        || pipes.iter().any(|&pipe| same_object(diagnostic, pipe))
    {
        return Err(refused());
    }
    let mut owner = 0;
    // SAFETY: diagnostic is a still-borrowed standard handle and the PID
    // output is caller-owned. Reject either end of a launcher-owned pipe.
    if unsafe { GetFileType(diagnostic) } != FILE_TYPE_PIPE
        || unsafe { GetNamedPipeServerProcessId(diagnostic, &mut owner) } == 0
        || owner == 0
        || owner == launcher_pid
    {
        return Err(refused());
    }
    duplicate_stream(diagnostic)
}

/// Only provenance. The Electron proof borrows the original read end, never
/// the connected write end. Do not consume wire bytes or enter the receiver.
pub fn verify_launcher() -> io::Result<()> {
    let (peer, mut receipt) = with_launcher_package(|root| {
        // SAFETY: borrow the two standards; their lifetime is this child.
        let peer = LauncherPeer::with_streams(
            root,
            LAUNCHER,
            [unsafe { GetStdHandle(STD_INPUT_HANDLE) }],
        )?;
        let diagnostic = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
        let receipt = receipt_stream(diagnostic, &peer.pipes, peer.pid)?;
        Ok((peer, receipt))
    })?;
    // Publish nothing until the package directory fence has also closed cleanly.
    if !peer.current() {
        return Err(refused());
    }
    receipt.write_all(ISSUER_RECEIPT)?;
    // Main accepts the exact receipt only with clean process retirement.
    if !peer.current() {
        return Err(refused());
    }
    Ok(())
}

struct Streams {
    input: File,
    output: File,
}

impl Read for Streams {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        self.input.read(into)
    }
}

impl Write for Streams {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.output.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

impl AsRawHandle for Streams {
    fn as_raw_handle(&self) -> HANDLE {
        // The shared actor polls only the input handle for terminal delivery.
        self.input.as_raw_handle()
    }
}

fn admits(frame: &NativeRequest) -> bool {
    matches!(frame.action.as_str(), "clipboard_read" | "clipboard_write")
        && frame.app.is_none()
        && frame.target.is_none()
        && frame.member.is_none()
        && frame.max.is_none()
        && frame.display_id.is_none()
        && frame.observation.is_none()
        && frame.previous.is_none()
        && frame.poll_ms.is_none()
        && frame.stable_ms.is_none()
}

pub fn serve() -> io::Result<()> {
    with_launcher_peer(|peer| {
        let mut in_job = 0;
        // SAFETY: process pseudohandle and valid out parameter. The launcher,
        // not this check, proves exact assignment to its non-breakaway Job.
        if unsafe { IsProcessInJob(GetCurrentProcess(), null_mut(), &mut in_job) } == 0
            || in_job == 0
        {
            return Err(refused());
        }
        let current = || peer.current();
        if std::env::var_os("REL_AI_MCP_CONFIG")
            .is_some_and(|path| !path.is_empty() && !Path::new(&path).is_absolute())
        {
            return Err(refused());
        }
        // The measured launcher supplies its owner environment. No profile
        // path, app target, credentials or Work lease are accepted from JSON.
        let source = ConfigLocation::from_process().map_err(|_| refused())?;
        let mut channel = BufReader::new(Streams {
            input: duplicate_stream(peer.pipes[0])?,
            output: duplicate_stream(peer.pipes[1])?,
        });
        // Run only once. An unacknowledged terminal is not clean retirement,
        // not permission to fall back and not another attempt.
        if dispatch(
            &mut channel,
            &source,
            &current,
            CLIPBOARD_REQUEST_LIMIT,
            admits,
        )
        .map_err(|_| refused())?
        {
            Ok(())
        } else {
            Err(refused())
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn launcher_clipboard_scope_is_closed() {
        let seed = || {
            json!({
                "version":1, "requestId":"8e513025-6a9c-4ece-accd-6796ffb81d77",
                "workspace":"inert-fixture", "action":"clipboard_read",
                "arguments":{"action":"clipboard_read"}
            })
        };
        let valid: NativeRequest = serde_json::from_value(seed()).unwrap();
        assert!(admits(&valid));
        let mut write = seed();
        write["action"] = json!("clipboard_write");
        write["arguments"] = json!({"action":"clipboard_write","text":"inert"});
        assert!(admits(&serde_json::from_value(write).unwrap()));
        for (field, value) in [
            ("action", json!("screenshot")),
            ("app", json!("not an app target")),
            ("member", json!({})),
            ("max", json!(1)),
            ("displayId", json!("screen")),
            ("observation", json!({})),
            ("previous", json!("frame")),
            ("pollMs", json!(1)),
            ("stableMs", json!(1)),
        ] {
            let mut frame = seed();
            frame[field] = value;
            assert!(!admits(&serde_json::from_value(frame).unwrap()));
        }
        for field in ["workId", "profile", "serverPid", "pipe"] {
            let mut frame = seed();
            frame[field] = json!("caller input");
            assert!(serde_json::from_value::<NativeRequest>(frame).is_err());
        }
    }

    #[test]
    fn launcher_profile_needs_exact_package_shape() {
        let root = Path::new(r"C:\example\Rel.AI MCP");
        let worker = root.join(r"resources\bin\relai-native\desktop-backend\relai-mcp.exe");
        assert_eq!(package_root(&worker), Some(root));
        for bad in [
            Path::new(r"C:\unpacked\relai-mcp.exe"),
            Path::new(r"resources\bin\relai-native\desktop-backend\relai-mcp.exe"),
            Path::new(r"C:\unpacked\resources\bin\relai-native\desktop-backend\other.exe"),
        ] {
            assert!(package_root(bad).is_none());
        }
    }

    #[test]
    fn launcher_client_rejects_server_end_and_self_created_connection() {
        let name = super::super::native_pipe_name().unwrap();
        let server = super::super::open_effect_listener(&name).unwrap();
        let client = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&name)
            .unwrap();
        assert!(client_server_id(server.as_raw_handle()).is_err());
        assert!(client_server_id(client.as_raw_handle()).is_err());
    }

    #[test]
    fn receipt_stdio_rejects_duplicate_control_handles_and_issuer_pipes() {
        let pair = || {
            let name = super::super::native_pipe_name().unwrap();
            let server = super::super::open_effect_listener(&name).unwrap();
            let client = OpenOptions::new()
                .read(true)
                .write(true)
                .open(&name)
                .unwrap();
            (server, client)
        };
        let (_server1, input) = pair();
        let (_server2, output) = pair();
        let (_server3, diagnostic) = pair();
        let pipes = [input.as_raw_handle(), output.as_raw_handle()];
        let alias = duplicate_stream(pipes[1]).unwrap();
        assert_ne!(pipes[1], alias.as_raw_handle());
        assert!(same_object(pipes[1], alias.as_raw_handle()));
        assert!(receipt_stream(alias.as_raw_handle(), &pipes, u32::MAX).is_err());
        assert!(receipt_stream(null_mut(), &pipes, u32::MAX).is_err());
        assert!(receipt_stream(diagnostic.as_raw_handle(), &pipes, std::process::id()).is_err());
        assert!(receipt_stream(diagnostic.as_raw_handle(), &pipes, u32::MAX).is_ok());
    }
}
