//! Test-only executable. Re-executes itself in fixed, inert fixture modes.
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
mod native {
    use relai_rust::process_runtime::{
        Completed, Failure, Limits, ProcessSpec, Stream, run_single_process,
    };
    use std::{
        env,
        ffi::OsString,
        fs,
        io::{self, Read, Write},
        os::{fd::AsRawFd, unix::ffi::OsStringExt},
        path::{Path, PathBuf},
        process::Command,
        sync::atomic::{AtomicBool, Ordering},
        thread,
        time::{Duration, Instant},
    };

    fn child(args: &[OsString]) {
        match args[0].to_str().unwrap() {
            "silent" => (),
            "exit7" => {
                print!("  output  ");
                eprint!("  diagnostic  ");
                std::process::exit(7);
            }
            "signal" => {
                io::stdout().write_all(b"incomplete").unwrap();
                io::stdout().flush().unwrap();
                // SAFETY: this fixture terminates only itself.
                unsafe {
                    libc::raise(libc::SIGKILL);
                }
            }
            "show" => {
                assert_eq!(env::vars_os().count(), 0);
                assert_eq!(io::stdin().read(&mut [0; 1]).unwrap(), 0);
                assert_eq!(env::current_dir().unwrap(), Path::new(&args[1]));
                assert_eq!(args[2], OsString::from_vec(vec![b'-', b' ', 0xff, b':']));
                io::stdout().write_all(b"raw\0out\xff").unwrap();
                io::stderr().write_all(b"raw\0err\xfe").unwrap();
                std::process::exit(7);
            }
            "streams" => {
                for _ in 0..64 {
                    io::stdout().write_all(&[b'O'; 4096]).unwrap();
                    io::stderr().write_all(&[b'E'; 4096]).unwrap();
                }
            }
            "write-out" => io::stdout().write_all(b"12345").unwrap(),
            "write-err" => io::stderr().write_all(b"12345").unwrap(),
            "hold" => {
                fs::write("ready", b"ready").unwrap();
                thread::sleep(Duration::from_secs(10));
            }
            "helper" => {
                // Even this benign, fixed helper cannot be admitted here.
                io::stdout().write_all(b"not a complete result").unwrap();
                io::stdout().flush().unwrap();
                let _ = Command::new(env::current_exe().unwrap())
                    .args(["--child", "helper-started"])
                    .status();
                panic!("unexpected return from helper request");
            }
            "helper-started" => fs::write("helper-started", b"not expected").unwrap(),
            "fd" => {
                let name = PathBuf::from("/proc/self/fd").join(&args[1]);
                assert_ne!(
                    fs::read_link(name).ok().as_deref(),
                    Some(Path::new(&args[2]))
                );
            }
            _ => panic!("unknown fixture"),
        }
    }
    fn invoke(
        program: &Path,
        cwd: &Path,
        args: &[OsString],
        l: Limits,
        c: &AtomicBool,
    ) -> Result<Completed, Failure> {
        let mut args2: Vec<OsString> = vec!["--child".into()];
        args2.extend_from_slice(args);
        run_single_process(
            &ProcessSpec {
                executable: program,
                cwd,
                args: &args2,
            },
            l,
            c,
        )
    }
    fn no_unreaped_children() {
        // SAFETY: the standalone driver is the sole parent and has no other jobs.
        let pid = unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) };
        assert_eq!(pid, -1, "unexpected outstanding child {pid}");
        assert_eq!(
            io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD)
        );
    }
    pub fn main() {
        let args: Vec<OsString> = env::args_os().skip(1).collect();
        if args.first().is_some_and(|v| v == "--child") {
            child(&args[1..]);
            return;
        }
        let program = env::current_exe().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        let off = AtomicBool::new(false);
        let limits = Limits {
            timeout: Duration::from_secs(4),
            max_stdout: 262_144,
            max_stderr: 262_144,
        };
        let run = |args: &[OsString], l, c: &AtomicBool| invoke(&program, cwd, args, l, c);
        let norm = |mode: &str| run(&[mode.into()], limits, &off);
        if args == [OsString::from("--observations")] {
            let mut rows = Vec::new();
            for mode in ["silent", "write-out", "write-err", "exit7"] {
                let o = norm(mode).unwrap();
                rows.push(serde_json::json!([
                    mode,
                    o.status.code(),
                    String::from_utf8(o.stdout).unwrap(),
                    String::from_utf8(o.stderr).unwrap()
                ]));
            }
            let before = run(&["hold".into()], limits, &AtomicBool::new(true));
            assert!(matches!(before, Err(Failure::CancelledBeforeStart)));
            rows.push(serde_json::json!(["precancel", false, true, false]));
            let during = run(
                &["hold".into()],
                Limits {
                    timeout: Duration::from_millis(180),
                    ..limits
                },
                &off,
            );
            assert!(matches!(during, Err(Failure::TimedOut)));
            rows.push(serde_json::json!(["timeout", true, false, true]));
            println!("{}", serde_json::to_string(&rows).unwrap());
            no_unreaped_children();
            return;
        }
        let result = run(
            &[
                "show".into(),
                cwd.into(),
                OsString::from_vec(vec![b'-', b' ', 0xff, b':']),
            ],
            limits,
            &off,
        )
        .unwrap();
        assert_eq!(result.status.code(), Some(7));
        assert_eq!(result.stdout, b"raw\0out\xff");
        assert_eq!(result.stderr, b"raw\0err\xfe");
        let result = norm("streams").unwrap();
        assert!(result.status.success());
        assert_eq!(result.stdout, vec![b'O'; 262_144]);
        assert_eq!(result.stderr, vec![b'E'; 262_144]);
        let result = run(
            &["silent".into()],
            Limits {
                max_stdout: 0,
                max_stderr: 0,
                ..limits
            },
            &off,
        )
        .unwrap();
        assert!(result.status.success() && result.stdout.is_empty() && result.stderr.is_empty());

        for (mode, stdout) in [("write-out", true), ("write-err", false)] {
            let result = run(
                &[mode.into()],
                Limits {
                    max_stdout: 5,
                    max_stderr: 5,
                    ..limits
                },
                &off,
            )
            .unwrap();
            assert!(result.status.success());
            assert_eq!(if stdout { result.stdout } else { result.stderr }, b"12345");
            let failure = run(
                &[mode.into()],
                Limits {
                    max_stdout: 4,
                    max_stderr: 4,
                    ..limits
                },
                &off,
            )
            .unwrap_err();
            assert!(matches!(
                (stdout, failure),
                (true, Failure::OutputLimit(Stream::Stdout))
                    | (false, Failure::OutputLimit(Stream::Stderr))
            ));
            no_unreaped_children();
        }

        let f = fs::File::create(cwd.join("owner-fd")).unwrap();
        // SAFETY: f owns this FD; intentional ambient fixture descriptor.
        assert_eq!(unsafe { libc::fcntl(f.as_raw_fd(), libc::F_SETFD, 0) }, 0);
        assert!(
            run(
                &[
                    "fd".into(),
                    f.as_raw_fd().to_string().into(),
                    cwd.join("owner-fd").into()
                ],
                limits,
                &off
            )
            .unwrap()
            .status
            .success()
        );

        assert!(matches!(norm("helper"), Err(Failure::PolicySignal)));
        assert!(!cwd.join("helper-started").exists());
        assert!(matches!(
            norm("signal"),
            Err(Failure::Signalled(libc::SIGKILL))
        ));
        no_unreaped_children();

        let on = AtomicBool::new(true);
        assert!(matches!(
            run(&["hold".into()], limits, &on),
            Err(Failure::CancelledBeforeStart)
        ));
        assert!(!cwd.join("ready").exists());
        let t = Instant::now();
        assert!(matches!(
            run(
                &["hold".into()],
                Limits {
                    timeout: Duration::from_millis(180),
                    ..limits
                },
                &off
            ),
            Err(Failure::TimedOut)
        ));
        assert!(t.elapsed() < Duration::from_secs(3));
        assert!(cwd.join("ready").is_file());
        no_unreaped_children();
        fs::remove_file(cwd.join("ready")).unwrap();
        let cancelled = AtomicBool::new(false);
        thread::scope(|scope| {
            let a = scope.spawn(|| run(&["hold".into()], limits, &cancelled));
            let end = Instant::now() + Duration::from_secs(2);
            while !cwd.join("ready").exists() {
                assert!(Instant::now() < end, "fixture did not signal readiness");
                thread::sleep(Duration::from_millis(2));
            }
            assert!(matches!(norm("silent"), Err(Failure::Busy)));
            cancelled.store(true, Ordering::Release);
            assert!(matches!(a.join().unwrap(), Err(Failure::Cancelled)));
        });
        no_unreaped_children();
        assert!(norm("silent").unwrap().status.success());

        assert!(matches!(
            invoke(Path::new("relative"), cwd, &[], limits, &off),
            Err(Failure::InvalidInput(_))
        ));
        assert!(matches!(
            run(&[OsString::from_vec(b"a\0b".to_vec())], limits, &off),
            Err(Failure::InvalidInput(_))
        ));
        assert!(matches!(
            run(
                &[],
                Limits {
                    max_stdout: usize::MAX,
                    ..limits
                },
                &off
            ),
            Err(Failure::InvalidInput(_))
        ));
        assert!(matches!(
            run(
                &[],
                Limits {
                    timeout: Duration::ZERO,
                    ..limits
                },
                &off
            ),
            Err(Failure::InvalidInput(_))
        ));
        let no = cwd.join("missing");
        assert!(matches!(
            invoke(&no, cwd, &[], limits, &off),
            Err(Failure::BeforeStart(_))
        ));
        let text = cwd.join("not-elf");
        fs::write(&text, b"plain fixture, not a native executable").unwrap();
        assert!(matches!(
            invoke(&text, cwd, &[], limits, &off),
            Err(Failure::BeforeStart(_))
        ));
        let link = cwd.join("program-link");
        std::os::unix::fs::symlink(&program, &link).unwrap();
        assert!(matches!(
            invoke(&link, cwd, &[], limits, &off),
            Err(Failure::BeforeStart(_))
        ));
        no_unreaped_children();
        // SAFETY: change SIGCHLD only in this standalone driver with no other
        // children or threads and restore the original disposition immediately.
        unsafe {
            let before = libc::signal(libc::SIGCHLD, libc::SIG_IGN);
            assert_ne!(before, libc::SIG_ERR);
            assert!(matches!(norm("silent"), Err(Failure::BeforeStart(_))));
            assert_ne!(libc::signal(libc::SIGCHLD, before), libc::SIG_ERR);
        }
        assert!(norm("silent").unwrap().status.success());
        no_unreaped_children();
        println!(
            "Owned process: exact streams and limits, explicit environment/FD/cwd/argv boundaries, timeout/cancellation, exclusive admission and kernel no-helper gate passed."
        );
    }
}
fn main() {
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    native::main();
    #[cfg(not(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    )))]
    println!("owned_process: unsupported platform; no native backend tested");
}
