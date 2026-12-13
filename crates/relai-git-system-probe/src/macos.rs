//! Only the already-installed Apple Command Line Tools binary. The system
//! launcher may offer to install developer tools; never invoke it or search PATH.
use std::{
    ffi::{CStr, OsStr},
    fs::{self, File, Metadata},
    io::{self, PipeReader, PipeWriter, Read},
    os::{
        fd::AsRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::Path,
    ptr,
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

const GIT: &CStr = c"/Library/Developer/CommandLineTools/usr/bin/git";
static CHECK: Mutex<()> = Mutex::new(());

fn trusted(meta: &Metadata) -> bool {
    meta.uid() == 0 && meta.mode() & 0o022 == 0
}

fn developer_git() -> Option<File> {
    let path = Path::new(OsStr::from_bytes(GIT.to_bytes()));
    for parent in path
        .ancestors()
        .skip(1)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        let meta = fs::symlink_metadata(parent).ok()?;
        if !meta.is_dir() || !trusted(&meta) {
            return None;
        }
    }
    let mut file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || !trusted(&meta) || meta.mode() & 0o6100 != 0o100 {
        return None;
    }
    // Refuse scripts, including wrappers. Accept a native 64-bit Mach-O or
    // universal binary; Darwin selects the executable slice on this host.
    let mut magic = [0; 4];
    file.read_exact(&mut magic).ok()?;
    match u32::from_be_bytes(magic) {
        0xcffa_edfe | 0xcafe_babe | 0xcafe_babf => Some(file),
        _ => None,
    }
}

fn identity(file: &File) -> Option<(u64, u64, i64, i64)> {
    let meta = file.metadata().ok()?;
    Some((meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()))
}

/// No shell, helpers, parent environment, inherited app descriptors, or project cwd.
fn launch(stdout: PipeWriter, stderr: PipeWriter) -> Option<libc::pid_t> {
    if stdout.as_raw_fd() < 3 || stderr.as_raw_fd() < 3 {
        return None;
    }
    let argv = [
        GIT.as_ptr().cast_mut(),
        c"--version".as_ptr().cast_mut(),
        ptr::null_mut(),
    ];
    let env = [ptr::null_mut()];
    let mut pid = 0;
    let mut actions = ptr::null_mut();
    let mut attrs = ptr::null_mut();
    // SAFETY: both pipes remain owned until spawn returns. The C strings are
    // static, argv/env are null-terminated, and initialized handles are destroyed
    // exactly once, including when an action or launch fails.
    unsafe {
        if libc::posix_spawn_file_actions_init(&mut actions) != 0 {
            return None;
        }
        if libc::posix_spawnattr_init(&mut attrs) != 0 {
            libc::posix_spawn_file_actions_destroy(&mut actions);
            return None;
        }
        let ok = libc::posix_spawnattr_setflags(
            &mut attrs,
            libc::POSIX_SPAWN_CLOEXEC_DEFAULT as libc::c_short,
        ) == 0
            && libc::posix_spawn_file_actions_addchdir_np(&mut actions, c"/".as_ptr()) == 0
            && libc::posix_spawn_file_actions_addopen(
                &mut actions,
                0,
                c"/dev/null".as_ptr(),
                libc::O_RDONLY,
                0,
            ) == 0
            && libc::posix_spawn_file_actions_adddup2(&mut actions, stdout.as_raw_fd(), 1) == 0
            && libc::posix_spawn_file_actions_adddup2(&mut actions, stderr.as_raw_fd(), 2) == 0
            && libc::posix_spawn(
                &mut pid,
                GIT.as_ptr(),
                &actions,
                &attrs,
                argv.as_ptr(),
                env.as_ptr(),
            ) == 0;
        libc::posix_spawnattr_destroy(&mut attrs);
        libc::posix_spawn_file_actions_destroy(&mut actions);
        (ok && pid > 1).then_some(pid)
    }
}

// Only signal our direct unreaped child after waitpid confirms it is live.
// None means cleanup is unconfirmed: do not start another child in this app.
fn wait(pid: libc::pid_t, mut deadline: Instant) -> Option<bool> {
    let mut stopped = false;
    loop {
        let mut status = 0;
        // SAFETY: a positive pid came directly from spawn; status is writable.
        let found = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
        if found == pid {
            return Some(!stopped && status == 0 && Instant::now() < deadline);
        }
        if found < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
                && Instant::now() < deadline
            {
                continue;
            }
            return None;
        }
        if Instant::now() >= deadline {
            if stopped {
                return None;
            }
            // SAFETY: waitpid above returned zero; we are its only reaper.
            unsafe { libc::kill(pid, libc::SIGKILL) };
            stopped = true;
            deadline = Instant::now() + Duration::from_millis(500);
        }
        thread::sleep(Duration::from_millis(10));
    }
}

// Read only after confirmed exit. A version fits in a pipe; excess output
// either fails the cap or blocks the child until the bounded timeout above.
fn bounded(pipe: PipeReader) -> Option<Vec<u8>> {
    let fd = pipe.as_raw_fd();
    // SAFETY: pipe owns this read end for both fcntl calls.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return None;
        }
    }
    let mut bytes = Vec::new();
    pipe.take(4097).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= 4096).then_some(bytes)
}

pub(crate) fn probe() -> Option<String> {
    let slot = CHECK.try_lock().ok()?;
    let held = developer_git()?;
    let before = identity(&held)?;
    let (out, stdout) = io::pipe().ok()?;
    let (err, stderr) = io::pipe().ok()?;
    let deadline = Instant::now() + Duration::from_secs(3);
    let pid = launch(stdout, stderr)?;
    let Some(success) = wait(pid, deadline) else {
        std::mem::forget(slot);
        return None;
    };
    if !success || identity(&held)? != before || identity(&developer_git()?)? != before {
        return None;
    }
    crate::version::apple_receipt(success, &bounded(out)?, &bounded(err)?).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn output_requires_eof_and_exact_bounds() {
        let (reader, mut writer) = io::pipe().unwrap();
        writer
            .write_all(b"git version 2.39.5 (Apple Git-154)\n")
            .unwrap();
        assert_eq!(bounded(reader), None);
        drop(writer);
        for count in [4096, 4097] {
            let (reader, mut writer) = io::pipe().unwrap();
            writer.write_all(&vec![b'a'; count]).unwrap();
            drop(writer);
            assert_eq!(bounded(reader).is_some(), count == 4096);
        }
    }
}
