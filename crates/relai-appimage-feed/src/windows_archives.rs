//! Own the Windows unpacked builder and the subsequent release archive pair.
//! The existing Electron engine still creates the app and installer bytes.
use super::{Result, Target, generate, nsis, open_input, windows_backend::directory};
use semver::Version;
use std::{
    env,
    ffi::{OsStr, OsString},
    io,
    mem::size_of_val,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::{from_ref, null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{
        DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_INSUFFICIENT_BUFFER, GetLastError, HANDLE,
        INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    },
    Storage::FileSystem::{
        FILE_TYPE, FILE_TYPE_CHAR, FILE_TYPE_DISK, FILE_TYPE_PIPE, FILE_TYPE_REMOTE,
        FILE_TYPE_UNKNOWN, GetFileType,
    },
    System::{
        Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
        JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
            JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectExtendedLimitInformation, SetInformationJobObject,
        },
        Threading::{
            CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
            EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetExitCodeProcess, INFINITE,
            InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
            PROC_THREAD_ATTRIBUTE_JOB_LIST, PROCESS_INFORMATION, STARTF_USESHOWWINDOW,
            STARTF_USESTDHANDLES, STARTUPINFOEXW, UpdateProcThreadAttribute,
            WaitForMultipleObjects, WaitForSingleObject,
        },
    },
};

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

// A normal non-detached Node child is killed by its parent's libuv job.
// That job allows silent breakaway for grandchildren, so a bare Command
// here would orphan the archive workers on loss of the packaging process.
// Match Node's direct-child job flags; do not request a runner breakaway.
fn build_job(allow_breakaway: bool) -> io::Result<OwnedHandle> {
    // SAFETY: default security => unnamed, non-inheritable, uniquely owned.
    let handle = unsafe { CreateJobObjectW(null(), null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    let job = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags =
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
    if allow_breakaway {
        limits.BasicLimitInformation.LimitFlags |=
            JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
    }
    // SAFETY: job and complete limit record remain live for the call.
    check(unsafe {
        SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            from_ref(&limits).cast(),
            size_of_val(&limits) as u32,
        )
    })?;
    Ok(job)
}

// The Node host passes raw argv, never a shell command. Match libuv's
// quoting of empty arguments, embedded quotes, and terminal backslashes.
fn command_line(args: &[&OsStr]) -> Vec<u16> {
    let mut out = Vec::new();
    for arg in args {
        if !out.is_empty() {
            out.push(32);
        }
        if !arg.is_empty() && !arg.encode_wide().any(|ch| matches!(ch, 9 | 32 | 34)) {
            out.extend(arg.encode_wide());
            continue;
        }
        out.push(34);
        let mut slashes = 0;
        for ch in arg.encode_wide() {
            if ch == 34 {
                out.extend(std::iter::repeat_n(92, slashes + 1));
            }
            out.push(ch);
            slashes = if ch == 92 { slashes + 1 } else { 0 };
        }
        out.extend(std::iter::repeat_n(92, slashes));
        out.push(34);
    }
    out.push(0);
    out
}

// The opaque list must be destroyed before its aligned storage is freed.
struct Attributes(Vec<usize>);
impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: constructed only after successful initialization.
        unsafe { DeleteProcThreadAttributeList(self.0.as_mut_ptr().cast()) };
    }
}

// Match libuv's inherited-fd CRT flags. UNKNOWN can be a valid device
// only if the immediately captured Win32 error is clear.
fn crt_flags(kind: FILE_TYPE, last_error: u32) -> io::Result<u8> {
    match kind {
        FILE_TYPE_DISK => Ok(0x01), // OPEN
        FILE_TYPE_PIPE => Ok(0x09), // OPEN | PIPE
        FILE_TYPE_UNKNOWN if last_error != 0 => {
            Err(io::Error::from_raw_os_error(last_error as i32))
        }
        FILE_TYPE_CHAR | FILE_TYPE_REMOTE | FILE_TYPE_UNKNOWN => Ok(0x41), // OPEN | DEVICE
        _ => Err(io::Error::other("unexpected inherited stdio type")),
    }
}

fn launch(job: &OwnedHandle, executable: &OsStr, mut command: Vec<u16>) -> io::Result<OwnedHandle> {
    let program: Vec<_> = executable.encode_wide().chain([0]).collect();
    let mut stdio = [INVALID_HANDLE_VALUE; 3];
    let mut inherited = Vec::new();
    // Same CRT fd layout as Node's process-stdio.c: count, flags, handles.
    let mut crt = [0_u8; 7 + 3 * size_of::<HANDLE>()];
    crt[0] = 3;
    // SAFETY: each duplicate belongs to this process and lives across
    // CreateProcessW. Only these stdio duplicates are ever inheritable.
    unsafe {
        let current = GetCurrentProcess();
        for (i, id) in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
            .into_iter()
            .enumerate()
        {
            let handle = GetStdHandle(id);
            if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
                // A missing slot stays absent; never silently discard an
                // advertised non-null handle that cannot be duplicated.
                check(DuplicateHandle(
                    current,
                    handle,
                    current,
                    &mut stdio[i],
                    0,
                    1,
                    DUPLICATE_SAME_ACCESS,
                ))?;
                inherited.push(OwnedHandle::from_raw_handle(stdio[i]));
                let kind = GetFileType(stdio[i]);
                crt[4 + i] = crt_flags(kind, GetLastError())?;
            }
            let offset = 7 + i * size_of::<HANDLE>();
            crt[offset..offset + size_of::<HANDLE>()]
                .copy_from_slice(&(stdio[i] as usize).to_ne_bytes());
        }
    }
    let handles: Vec<_> = inherited.iter().map(AsRawHandle::as_raw_handle).collect();
    let job_handle = job.as_raw_handle();
    let mut bytes = 0;
    let count = if handles.is_empty() { 1 } else { 2 };
    // SAFETY: the first call only sizes the attribute list. The handles
    // and their backing arrays stay live through attribute-list deletion.
    unsafe {
        if InitializeProcThreadAttributeList(null_mut(), count, 0, &mut bytes) != 0
            || GetLastError() != ERROR_INSUFFICIENT_BUFFER
            || bytes == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut storage = vec![0_usize; bytes.div_ceil(size_of::<usize>())];
        let list = storage.as_mut_ptr().cast();
        check(InitializeProcThreadAttributeList(
            list, count, 0, &mut bytes,
        ))?;
        let _attributes = Attributes(storage);
        check(UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
            from_ref(&job_handle).cast(),
            size_of::<HANDLE>(),
            null_mut(),
            null(),
        ))?;
        if !handles.is_empty() {
            check(UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_ptr().cast(),
                size_of_val(handles.as_slice()),
                null_mut(),
                null(),
            ))?;
        }
        // Atomic assignment, as in the native process host. No unowned
        // suspended interval, post-spawn adoption or uncontained retry.
        let mut info = STARTUPINFOEXW::default();
        info.lpAttributeList = list;
        let startup = &mut info.StartupInfo;
        startup.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.dwFlags = STARTF_USESTDHANDLES | STARTF_USESHOWWINDOW;
        startup.wShowWindow = 0; // SW_HIDE, not a new or detached console.
        startup.cbReserved2 = crt.len() as u16;
        startup.lpReserved2 = crt.as_mut_ptr();
        [startup.hStdInput, startup.hStdOutput, startup.hStdError] = stdio;
        let mut child = PROCESS_INFORMATION::default();
        // SAFETY: paths and arguments are NUL-free OS strings, terminated
        // above. The host supplies the unmodified cwd and worker environment.
        check(CreateProcessW(
            program.as_ptr(),
            command.as_mut_ptr(),
            null(),
            null(),
            i32::from(!handles.is_empty()),
            CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
            null(),
            null(),
            from_ref(&info).cast(),
            &mut child,
        ))?;
        drop(OwnedHandle::from_raw_handle(child.hThread));
        Ok(OwnedHandle::from_raw_handle(child.hProcess))
    }
}

// Cargo and all of its descendants remain in a non-breakaway job. The Node
// bootstrap keeps its independent 600 s limit and bounded stdout/stderr.
pub(super) fn compile_backend(cargo: &Path, manifest: &Path, target: &Path) -> Result<()> {
    use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
    let args = [
        cargo.as_os_str(),
        OsStr::new("build"),
        OsStr::new("--manifest-path"),
        manifest.as_os_str(),
        OsStr::new("--bin"),
        OsStr::new("relai-mcp"),
        OsStr::new("--features"),
        OsStr::new(concat!(
            "desktop-project-folder,desktop-window-session,desktop-project-status,",
            "desktop-tunnel-vault,desktop-update-handoff,desktop-clipboard-launcher-worker"
        )),
        OsStr::new("--target"),
        OsStr::new(super::windows_backend::TRIPLE),
        OsStr::new("--target-dir"),
        target.as_os_str(),
        OsStr::new("--locked"),
        OsStr::new("--offline"),
        OsStr::new("--release"),
    ];
    let job = build_job(false)?;
    let child = launch(&job, cargo.as_os_str(), command_line(&args))?;
    // SAFETY: the handle is owned here until Cargo has exited.
    let wait = unsafe { WaitForSingleObject(child.as_raw_handle(), 600_000) };
    if wait != WAIT_OBJECT_0 {
        let error = if wait == WAIT_TIMEOUT {
            io::Error::new(io::ErrorKind::TimedOut, "Windows backend build timed out")
        } else {
            io::Error::last_os_error()
        };
        drop(job);
        // SAFETY: closing our only job handle terminates the entire tree.
        if unsafe { WaitForSingleObject(child.as_raw_handle(), INFINITE) } != WAIT_OBJECT_0 {
            return Err(io::Error::last_os_error().into());
        }
        return Err(error.into());
    }
    let mut code = 0;
    // SAFETY: Cargo has exited; its process handle is still open.
    check(unsafe { GetExitCodeProcess(child.as_raw_handle(), &mut code) })?;
    if code != 0 {
        return Err(format!("Windows backend build failed with exit code {code}.").into());
    }
    Ok(())
}

fn supervise<const N: usize>(node: &OsStr, builds: [(&str, Vec<u16>); N]) -> Result<()> {
    let job = build_job(true)?;
    let mut active = Vec::with_capacity(N);
    let result = (|| -> Result<()> {
        for (label, command) in builds {
            let process = launch(&job, node, command)
                .map_err(|err| format!("{label} artifact packaging could not start: {err}"))?;
            active.push((label, process));
        }
        while !active.is_empty() {
            let handles: Vec<_> = active
                .iter()
                .map(|(_, child)| child.as_raw_handle())
                .collect();
            // SAFETY: one or two distinct open process handles.
            let wait = unsafe {
                WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, INFINITE)
            };
            let index = wait.wrapping_sub(WAIT_OBJECT_0) as usize;
            if index >= active.len() {
                return Err(io::Error::last_os_error().into());
            }
            let (label, process) = active.swap_remove(index);
            let mut code = 0;
            // SAFETY: this exact process signaled; the handle is still held.
            check(unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) })?;
            if code != 0 {
                return Err(
                    format!("{label} artifact packaging failed with exit code {code}.").into(),
                );
            }
        }
        Ok(())
    })();
    // Preserve first-failure cancellation. Closing our only job handle
    // cancels the peer even on a partial launch. Reap before returning.
    drop(job);
    for (_, child) in active {
        // SAFETY: the exact process handle remains open through the wait.
        if unsafe { WaitForSingleObject(child.as_raw_handle(), INFINITE) } != WAIT_OBJECT_0 {
            return Err(io::Error::last_os_error().into());
        }
    }
    result
}

pub(super) enum Build {
    ReleaseStage,
    UnpackedStage,
    Archives(Version),
}

pub(super) fn run(build: Build, args: &[OsString]) -> Result<()> {
    let [stage, node, cli, extra @ ..] = args else {
        return Err("expected Windows staging, Node and electron-builder".into());
    };
    let cwd = env::current_dir()?;
    let node_path = Path::new(node);
    if !node_path.is_absolute()
        || !node_path
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| name.eq_ignore_ascii_case("node.exe"))
        || cwd.file_name() != Some(OsStr::new("electron"))
        || Path::new(cli) != cwd.join("node_modules/electron-builder/cli.js")
        || env::var("REL_AI_TARGET_PLATFORM").as_deref() != Ok("win32")
        || (matches!(build, Build::Archives(_))
            && env::var("ELECTRON_BUILDER_COMPRESSION_LEVEL").as_deref() != Ok("5"))
    {
        return Err("unexpected Windows builder or environment".into());
    }
    for arg in extra {
        let key = arg
            .to_str()
            .ok_or("invalid builder argument")?
            .split('=')
            .next()
            .unwrap();
        let name = key.trim_start_matches('-');
        if matches!(name, "publish" | "p" | "no-publish" | "no-p")
            || name.split('.').any(|part| part == "publish")
            || (key.starts_with('-')
                && !key.starts_with("--")
                && name.split('.').next().unwrap().contains('p'))
            || matches!(
                key,
                "--dir"
                    | "--prepackaged"
                    | "--pd"
                    | "--win"
                    | "--windows"
                    | "-w"
                    | "--mac"
                    | "--linux"
                    | "--x64"
                    | "--arm64"
                    | "--ia32"
                    | "--config.directories.output"
                    | "--c.directories.output"
                    | "-c.directories.output"
            )
            || (!matches!(build, Build::Archives(_))
                && matches!(
                    name,
                    "config.npmRebuild" | "c.npmRebuild" | "config.npm-rebuild" | "c.npm-rebuild"
                )
                && arg != "--config.npmRebuild=false")
        {
            return Err("reserved Windows builder argument".into());
        }
    }
    let _node = open_input(node_path)?;
    let _cli = open_input(Path::new(cli))?;
    let mut held = Vec::new();
    let stage = Path::new(stage);
    let Build::Archives(version) = build else {
        // The release and build-check wrappers have different output layouts.
        // Keep the private Cargo target out of the packaged application. The
        // afterPack hook uses this same target for the locked provenance writer.
        let (mode, parts, output): (_, &[&str], _) = match build {
            Build::ReleaseStage => ("release", &[".artifact-targets", "feed-target"], stage),
            Build::UnpackedStage => ("unpacked", &[], Path::new("../dist/build-check")),
            Build::Archives(_) => unreachable!(),
        };
        let target = directory(stage, parts, false, &mut held)?;
        if env::var_os("REL_AI_WINDOWS_BUILD_TARGET").as_deref() != Some(target.as_os_str()) {
            return Err("Windows staging and provenance targets differ".into());
        }
        let mut destination = OsString::from("--config.directories.output=");
        destination.push(output);
        let mut argv: Vec<&OsStr> = vec![
            node,
            cli,
            OsStr::new("--win"),
            OsStr::new("--dir"),
            OsStr::new("--config.npmRebuild=false"),
            &destination,
            OsStr::new("--publish"),
            OsStr::new("never"),
        ];
        argv.extend(extra.iter().map(OsString::as_os_str));
        supervise(node, [("Windows unpacked", command_line(&argv))])?;
        println!("RELAI_WINDOWS_UNPACKED_STAGE=rust mode={mode}");
        return Ok(());
    };
    let nsis = directory(stage, &["win-unpacked"], false, &mut held)?;
    let targets = directory(stage, &[".artifact-targets"], false, &mut held)?;
    let portable = directory(&targets, &["portable-win-unpacked"], false, &mut held)?;
    if !nsis.join("resources/app-update.yml").is_file()
        || portable.join("resources/app-update.yml").try_exists()?
    {
        return Err("Windows archive inputs do not have the expected updater layout".into());
    }
    let plan = |target: &str, input: &Path| {
        let mut output = OsString::from("--config.directories.output=");
        output.push(targets.join(format!("{target}-output")));
        let mut argv: Vec<&OsStr> = vec![
            node,
            cli,
            OsStr::new("--win"),
            OsStr::new(target),
            OsStr::new("--prepackaged"),
            input.as_os_str(),
            &output,
            OsStr::new("--publish"),
            OsStr::new("never"),
        ];
        argv.extend(extra.iter().map(OsString::as_os_str));
        command_line(&argv)
    };
    supervise(
        node,
        [
            ("NSIS", plan("nsis", &nsis)),
            ("portable", plan("portable", &portable)),
        ],
    )?;

    // Both builders have exited. Retain the admitted stage while producing the
    // feed from the final installer and collecting exactly the four named files.
    // The caller must still verify the collected bytes with the updater client.
    let output = directory(&targets, &["nsis-output"], false, &mut held)?;
    generate(&output, &version, &Target::WindowsNsis)?;
    nsis::collect(stage, &version)?;
    println!("RELAI_WINDOWS_ARCHIVE_BUILDS=rust nsis=true portable=true");
    println!("RELAI_WINDOWS_UPDATER_FEED=rust version={version} nsis=true");
    println!("RELAI_WINDOWS_COLLECTION=rust files=4 version={version}");
    Ok(())
}

#[test]
fn inherited_stdio_requires_a_real_file_type_or_a_clean_unknown() {
    use windows_sys::Win32::Foundation::ERROR_INVALID_HANDLE;
    assert_eq!(crt_flags(FILE_TYPE_UNKNOWN, 0).unwrap(), 0x41);
    assert_eq!(
        crt_flags(FILE_TYPE_UNKNOWN, ERROR_INVALID_HANDLE)
            .unwrap_err()
            .raw_os_error(),
        Some(ERROR_INVALID_HANDLE as i32)
    );
    // Last-error is unspecified on known types.
    for (kind, flags) in [
        (FILE_TYPE_DISK, 0x01),
        (FILE_TYPE_PIPE, 0x09),
        (FILE_TYPE_CHAR, 0x41),
        (FILE_TYPE_REMOTE, 0x41),
    ] {
        assert_eq!(crt_flags(kind, ERROR_INVALID_HANDLE).unwrap(), flags);
    }
}
