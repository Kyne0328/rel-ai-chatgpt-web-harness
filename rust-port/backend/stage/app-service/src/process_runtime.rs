//! Linux x86-64 single-process backend for trusted, preauthorized local tools.
//!
//! This is not an MCP operation, a shell, or a sandbox for arbitrary programs.
//! Callers supply trusted native ELF files and authorize arguments and cwd.
//! No PATH search, input, or inherited environment or extra file descriptors.
//! A kernel filter strictly disallows all child processes and threads. A
//! forbidden call terminates the process; no partial bytes can be published.
//! Do not substitute a process-group probe or unrestricted fallback.
//! Use on a blocking worker and local filesystem. Timeout includes preflight
//! and spawn but cannot interrupt synchronous open/exec; not hard real time.
//! Hosts must not independently reap these children or replace SIGCHLD handling.
//! No durable jobs, process trees, filesystem/network sandbox or Windows jobs.

use std::{
    ffi::{CString, OsString},
    fmt, fs,
    io::{self, PipeReader, Read},
    os::{
        fd::{AsRawFd, RawFd},
        unix::{
            ffi::OsStrExt,
            fs::{FileExt, OpenOptionsExt},
            process::{CommandExt, ExitStatusExt},
        },
    },
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    ptr,
    sync::{
        Mutex, TryLockError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const MAX_STREAM: usize = 8 * 1024 * 1024;
const MAX_ARGC: usize = 256;
const MAX_ARG_BYTES: usize = 128 * 1024;
const MAX_TIMEOUT: Duration = Duration::from_secs(30);
const CLEANUP_WINDOW: Duration = Duration::from_millis(750);
const TICK: Duration = Duration::from_millis(2);

// One host-wide slot. Retain a child handle when settlement is uncertain and
// block new work until the retained child is positively reaped.
static SLOT: Mutex<Option<Child>> = Mutex::new(None);

pub struct ProcessSpec<'a> {
    pub executable: &'a Path,
    pub cwd: &'a Path,
    pub args: &'a [OsString],
}

#[derive(Clone, Copy)]
pub struct Limits {
    pub timeout: Duration,
    pub max_stdout: usize,
    pub max_stderr: usize,
}

#[derive(Debug)]
pub struct Completed {
    /// Normal exit, not necessarily operation success (nonzero exit code).
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

#[derive(Debug)]
pub enum Failure {
    InvalidInput(&'static str),
    Busy,
    Quarantined,
    CancelledBeforeStart,
    TimedOutBeforeStart,
    BeforeStart(io::Error),
    Cancelled,
    TimedOut,
    OutputLimit(Stream),
    /// SIGSYS, either from the filter or another source.
    PolicySignal,
    Signalled(i32),
    Io(io::Error),
    /// A termination request is not proof that the job exited.
    CleanupUnconfirmed(Box<Failure>),
}
impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Failure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::BeforeStart(e) | Self::Io(e) => Some(e),
            Self::CleanupUnconfirmed(e) => Some(e.as_ref()),
            _ => None,
        }
    }
}

fn validate(spec: &ProcessSpec<'_>, limits: Limits) -> Result<Vec<CString>, Failure> {
    if !spec.executable.is_absolute() || !spec.cwd.is_absolute() {
        return Err(Failure::InvalidInput(
            "absolute executable and working directory required",
        ));
    }
    if limits.timeout.is_zero()
        || limits.timeout > MAX_TIMEOUT
        || limits.max_stdout > MAX_STREAM
        || limits.max_stderr > MAX_STREAM
    {
        return Err(Failure::InvalidInput("invalid timeout or stream budget"));
    }
    if spec.args.len() > MAX_ARGC {
        return Err(Failure::InvalidInput("too many arguments"));
    }
    let mut argv = Vec::with_capacity(spec.args.len() + 1);
    let mut remaining = MAX_ARG_BYTES;
    for s in
        std::iter::once(spec.executable.as_os_str()).chain(spec.args.iter().map(|a| a.as_os_str()))
    {
        let bytes = s.as_bytes();
        remaining = remaining
            .checked_sub(bytes.len().saturating_add(1))
            .ok_or(Failure::InvalidInput("argument byte budget exceeded"))?;
        argv.push(CString::new(bytes).map_err(|_| Failure::InvalidInput("argument contains NUL"))?);
    }
    Ok(argv)
}

fn pinned_inputs(spec: &ProcessSpec<'_>) -> io::Result<(fs::File, fs::File)> {
    // Handle-based exec/cwd and final nofollow pin the inspected objects.
    // Callers still have to trust parents and the executable contents.
    let program = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(spec.executable)?;
    if !program.metadata()?.is_file() {
        return Err(io::Error::other("expected regular native executable"));
    }
    let mut ident = [0u8; 4];
    program.read_exact_at(&mut ident, 0)?;
    if ident != *b"\x7fELF" {
        return Err(io::Error::other("expected native ELF executable"));
    }
    let directory = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(spec.cwd)?;
    Ok((program, directory))
}

fn prepare_pipe() -> io::Result<(PipeReader, std::io::PipeWriter)> {
    let (r, w) = std::io::pipe()?;
    let fd = r.as_raw_fd();
    // SAFETY: r owns a live FD during both calls; modify only the read end.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok((r, w))
}

const fn inst(code: u32, jt: u8, jf: u8, k: u32) -> libc::sock_filter {
    libc::sock_filter {
        code: code as u16,
        jt,
        jf,
        k,
    }
}
const LOAD: u32 = libc::BPF_LD | libc::BPF_W | libc::BPF_ABS;
const EQ: u32 = libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K;
const RET: u32 = libc::BPF_RET | libc::BPF_K;
const KILL: libc::sock_filter = inst(RET, 0, 0, libc::SECCOMP_RET_KILL_PROCESS);
const fn deny(syscall: libc::c_long) -> libc::sock_filter {
    inst(EQ, 0, 1, syscall as u32)
}

// Linux UAPI AUDIT_ARCH_X86_64. Reject x32 and alternate architectures before
// comparing syscall numbers. io_uring is not supported by this backend.
const FILTER: &[libc::sock_filter] = &[
    inst(
        LOAD,
        0,
        0,
        std::mem::offset_of!(libc::seccomp_data, arch) as u32,
    ),
    inst(EQ, 1, 0, 0xc000003e),
    KILL,
    inst(
        LOAD,
        0,
        0,
        std::mem::offset_of!(libc::seccomp_data, nr) as u32,
    ),
    inst(
        libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K,
        0,
        1,
        0x40000000,
    ),
    KILL,
    deny(libc::SYS_fork),
    KILL,
    deny(libc::SYS_vfork),
    KILL,
    deny(libc::SYS_clone),
    KILL,
    deny(libc::SYS_clone3),
    KILL,
    deny(libc::SYS_io_uring_setup),
    KILL,
    deny(libc::SYS_io_uring_enter),
    KILL,
    deny(libc::SYS_io_uring_register),
    KILL,
    inst(RET, 0, 0, libc::SECCOMP_RET_ALLOW),
];

#[derive(Clone, Copy)]
enum ChildEnvironment {
    Empty,
    // No caller-supplied variables. Only the sealed, synthetic status job uses this.
    SyntheticGit,
}

fn enter_and_exec(
    program: RawFd,
    directory: RawFd,
    args: &[CString],
    parent: libc::pid_t,
    environment: ChildEnvironment,
) -> io::Result<()> {
    let mut argv = [ptr::null(); MAX_ARGC + 2];
    for (dst, value) in argv.iter_mut().zip(args) {
        *dst = value.as_ptr();
    }
    let empty_env = [ptr::null::<libc::c_char>()];
    let fixture_env = [
        c"GIT_CONFIG_NOSYSTEM=1".as_ptr(),
        c"GIT_CONFIG_GLOBAL=/dev/null".as_ptr(),
        c"GIT_ATTR_NOSYSTEM=1".as_ptr(),
        c"GIT_ALLOW_PROTOCOL=".as_ptr(),
        c"GIT_OPTIONAL_LOCKS=0".as_ptr(),
        c"HOME=/dev/null".as_ptr(),
        c"XDG_CONFIG_HOME=/dev/null".as_ptr(),
        c"LC_ALL=C".as_ptr(),
        ptr::null(),
    ];
    let envp = match environment {
        ChildEnvironment::Empty => empty_env.as_ptr(),
        ChildEnvironment::SyntheticGit => fixture_env.as_ptr(),
    };
    let filter = libc::sock_fprog {
        len: FILTER.len() as u16,
        filter: FILTER.as_ptr().cast_mut(),
    };
    let core = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: after fork, use stack data, borrowed C strings, syscalls, and
    // errno only. The descriptors are owned by this closure until exec.
    unsafe {
        if libc::prctl(
            libc::PR_SET_PDEATHSIG,
            libc::SIGKILL as libc::c_ulong,
            0,
            0,
            0,
        ) != 0
            || libc::setrlimit(libc::RLIMIT_CORE, &core) != 0
            || libc::fchdir(directory) != 0
            || libc::syscall(
                libc::SYS_close_range,
                3u32,
                u32::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            ) != 0
            || libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1 as libc::c_ulong, 0, 0, 0) != 0
            || libc::syscall(
                libc::SYS_seccomp,
                libc::SECCOMP_SET_MODE_FILTER,
                0u32,
                &filter,
            ) != 0
        {
            return Err(io::Error::last_os_error());
        }
        if libc::getppid() != parent {
            return Err(io::Error::from_raw_os_error(libc::ECANCELED));
        }
        // No execvp/ENOEXEC shell fallback. Success never returns.
        libc::syscall(
            libc::SYS_execveat,
            program,
            c"".as_ptr(),
            argv.as_ptr(),
            envp,
            libc::AT_EMPTY_PATH,
        );
        Err(io::Error::last_os_error())
    }
}

fn ensure_waitable() -> io::Result<()> {
    // SAFETY: sigaction fills the provided output; no handler is changed.
    unsafe {
        let mut act = std::mem::MaybeUninit::<libc::sigaction>::uninit();
        if libc::sigaction(libc::SIGCHLD, ptr::null(), act.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        let act = act.assume_init();
        if act.sa_sigaction != libc::SIG_DFL || act.sa_flags & libc::SA_NOCLDWAIT != 0 {
            return Err(io::Error::other("exclusive waitable children required"));
        }
    }
    Ok(())
}

fn collect_one(
    r: &mut PipeReader,
    buf: &mut Vec<u8>,
    eof: &mut bool,
    max: usize,
    stream: Stream,
) -> Result<bool, Failure> {
    if *eof {
        return Ok(false);
    }
    let mut chunk = [0u8; 8192];
    match r.read(&mut chunk) {
        Ok(0) => {
            *eof = true;
            Ok(true)
        }
        Ok(n) if n > max - buf.len() => Err(Failure::OutputLimit(stream)),
        Ok(n) => {
            buf.extend_from_slice(&chunk[..n]);
            Ok(true)
        }
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            Ok(false)
        }
        Err(e) => Err(Failure::Io(e)),
    }
}

fn collect(
    child: &mut Child,
    mut out: PipeReader,
    mut err: PipeReader,
    limits: Limits,
    until: Instant,
    cancel: &AtomicBool,
) -> Result<Completed, Failure> {
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let (mut out_done, mut err_done, mut status) = (false, false, None);
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(Failure::Cancelled);
        }
        if Instant::now() >= until {
            return Err(Failure::TimedOut);
        }
        let a = collect_one(
            &mut out,
            &mut stdout,
            &mut out_done,
            limits.max_stdout,
            Stream::Stdout,
        )?;
        let b = collect_one(
            &mut err,
            &mut stderr,
            &mut err_done,
            limits.max_stderr,
            Stream::Stderr,
        )?;
        if status.is_none() {
            status = child.try_wait().map_err(Failure::Io)?;
        }
        if let Some(s) = status {
            if let Some(signal) = s.signal() {
                return Err(if signal == libc::SIGSYS {
                    Failure::PolicySignal
                } else {
                    Failure::Signalled(signal)
                });
            }
            if out_done && err_done {
                if cancel.load(Ordering::Acquire) {
                    return Err(Failure::Cancelled);
                }
                if Instant::now() >= until {
                    return Err(Failure::TimedOut);
                }
                return Ok(Completed {
                    status: s,
                    stdout,
                    stderr,
                });
            }
        }
        if !a && !b {
            thread::sleep(TICK.min(until.saturating_duration_since(Instant::now())));
        }
    }
}

fn stop(slot: &mut Option<Child>, reason: Failure) -> Failure {
    let Some(child) = slot.as_mut() else {
        return Failure::Quarantined;
    };
    // Never fall back to raw PID/group scans. Only wait on this handle
    // releases the slot, with exclusive child reaping as a host prerequisite.
    let mut sent = false;
    let until = Instant::now() + CLEANUP_WINDOW;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                *slot = None;
                return reason;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
            Err(_) => break,
            Ok(None) if !sent => match child.kill() {
                Ok(()) => sent = true,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                Err(_) => sent = true,
            },
            Ok(None) => (),
        }
        if Instant::now() >= until {
            break;
        }
        thread::sleep(TICK);
    }
    Failure::CleanupUnconfirmed(Box::new(reason))
}

pub fn run_single_process(
    spec: &ProcessSpec<'_>,
    limits: Limits,
    cancel: &AtomicBool,
) -> Result<Completed, Failure> {
    run_with_environment(spec, limits, cancel, ChildEnvironment::Empty)
}

// Only a sealed, internally-created synthetic repository can reach these
// commands. No inherited config, templates, helpers, PATH, or caller argv.
pub(crate) fn run_git_fixture_status(
    fixture: &crate::git_fixture::FixtureRoot,
    max_stdout: usize,
) -> Result<Completed, Failure> {
    run_git_review_fixture_status(
        fixture,
        &[],
        max_stdout,
        Duration::from_millis(1500),
        &AtomicBool::new(false),
    )
}

pub(crate) fn run_git_review_fixture_status(
    fixture: &crate::git_fixture::FixtureRoot,
    exact: &[crate::git_fixture::ReviewFile],
    max_stdout: usize,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<Completed, Failure> {
    use crate::git_observation::{Options, Porcelain, plan};
    if exact.len() > 5 {
        return Err(Failure::InvalidInput("Too many fixture status paths."));
    }
    let exact: Vec<_> = exact.iter().map(|file| file.path().to_owned()).collect();
    let status = plan(
        fixture.path(),
        Options {
            version: Porcelain::V2,
            max_output_bytes: Some(max_stdout),
            paths: (!exact.is_empty()).then_some(exact.as_slice()),
            ..Default::default()
        },
    )
    .map_err(Failure::BeforeStart)?;
    let mut args = git_fixture_options();
    args.extend(status.args.into_iter().map(OsString::from));
    // With an exact path, the planner has already inserted the '--'.
    let position = args
        .iter()
        .position(|arg| arg == "--")
        .unwrap_or(args.len());
    args.insert(position, "--ignore-submodules=all".into());
    run_fixture_git(
        fixture,
        &args,
        status.max_output_bytes,
        timeout.min(status.timeout),
        cancel,
    )
}

/// The enum admits only ordinary fixture leaves (never .env, paths from argv,
/// absolute paths, directories or external diff/text conversion).
pub(crate) fn run_git_review_fixture_diff(
    fixture: &crate::git_fixture::FixtureRoot,
    files: &[crate::git_fixture::ReviewFile],
    staged: bool,
    max_stdout: usize,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<Completed, Failure> {
    if files.is_empty() || files.len() > 5 {
        return Err(Failure::InvalidInput(
            "Git review requires bounded fixture paths",
        ));
    }
    let mut args = git_fixture_options();
    args.extend(
        [
            "--no-optional-locks",
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=all",
            "--no-color",
        ]
        .into_iter()
        .map(OsString::from),
    );
    if staged {
        args.push("--staged".into());
    }
    args.push("--".into());
    args.extend(
        files
            .iter()
            .map(|file| OsString::from(format!(":(literal){}", file.path()))),
    );
    run_fixture_git(fixture, &args, max_stdout, timeout, cancel)
}

fn git_fixture_options() -> Vec<OsString> {
    [
        "--git-dir=.git",
        "--work-tree=.",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.preloadIndex=false",
        "-c",
        "index.threads=1",
        "-c",
        "status.submoduleSummary=false",
        "-c",
        "core.excludesFile=/dev/null",
        "-c",
        "core.attributesFile=/dev/null",
    ]
    .into_iter()
    .map(OsString::from)
    .collect()
}

fn run_fixture_git(
    fixture: &crate::git_fixture::FixtureRoot,
    args: &[OsString],
    max_stdout: usize,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<Completed, Failure> {
    run_with_environment(
        &ProcessSpec {
            executable: Path::new("/usr/bin/git"),
            cwd: fixture.path(),
            args,
        },
        Limits {
            timeout,
            max_stdout,
            max_stderr: 8192,
        },
        cancel,
        ChildEnvironment::SyntheticGit,
    )
}

fn run_with_environment(
    spec: &ProcessSpec<'_>,
    limits: Limits,
    cancel: &AtomicBool,
    environment: ChildEnvironment,
) -> Result<Completed, Failure> {
    let started = Instant::now();
    let argv = validate(spec, limits)?;
    let until = started + limits.timeout;
    if cancel.load(Ordering::Acquire) {
        return Err(Failure::CancelledBeforeStart);
    }
    let mut slot = SLOT.try_lock().map_err(|e| match e {
        TryLockError::WouldBlock => Failure::Busy,
        TryLockError::Poisoned(_) => Failure::Quarantined,
    })?;
    if let Some(previous) = slot.as_mut() {
        if !matches!(previous.try_wait(), Ok(Some(_))) {
            return Err(Failure::Quarantined);
        }
        *slot = None;
    }
    ensure_waitable().map_err(Failure::BeforeStart)?;
    let (program, directory) = pinned_inputs(spec).map_err(Failure::BeforeStart)?;
    let (out, out_w) = prepare_pipe().map_err(Failure::BeforeStart)?;
    let (err, err_w) = prepare_pipe().map_err(Failure::BeforeStart)?;
    let mut command = Command::new(spec.executable);
    command
        .env_clear()
        .stdin(Stdio::null())
        .stdout(out_w)
        .stderr(err_w);
    let parent = std::process::id() as libc::pid_t;
    // SAFETY: enter_and_exec satisfies pre_exec's async-signal-safe restrictions.
    unsafe {
        command.pre_exec(move || {
            enter_and_exec(
                program.as_raw_fd(),
                directory.as_raw_fd(),
                &argv,
                parent,
                environment,
            )
        });
    }
    if cancel.load(Ordering::Acquire) {
        return Err(Failure::CancelledBeforeStart);
    }
    if Instant::now() >= until {
        return Err(Failure::TimedOutBeforeStart);
    }
    let child = command.spawn().map_err(Failure::BeforeStart)?;
    drop(command); // close the parent's extra output writers before draining
    let child = slot.insert(child);
    match collect(child, out, err, limits, until, cancel) {
        Ok(output) => {
            *slot = None;
            Ok(output)
        }
        Err(reason) => Err(stop(&mut slot, reason)),
    }
}
