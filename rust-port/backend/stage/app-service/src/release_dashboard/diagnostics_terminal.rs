// Narrow capability observation only. No endpoint or request can supply a
// path, flags, contents, command or executable, and no handle leaves probe().
#[cfg(target_os = "linux")]
pub(super) fn probe() -> bool {
    pair_is_terminal(open_pair())
}

#[cfg(not(target_os = "linux"))]
pub(super) fn probe() -> bool {
    false
}

#[cfg(target_os = "linux")]
fn open_pair() -> std::io::Result<(std::fs::File, std::fs::File)> {
    use std::{
        fs::{File, OpenOptions},
        io,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::fs::OpenOptionsExt,
        },
    };

    // Unix98 devpts allocates the peer with mount-selected ownership/mode.
    // Both fds are close-on-exec from creation and neither can become a
    // controlling terminal. Never look up or open a peer by its pathname.
    let flags = libc::O_NOCTTY | libc::O_CLOEXEC | libc::O_NONBLOCK;
    let master = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(flags)
        .open("/dev/ptmx")?;
    let unlocked: libc::c_int = 0;
    // SAFETY: the master remains owned; TIOCSPTLCK expects an int pointer
    // readable for this synchronous call. Only the freshly allocated pair
    // is unlocked; no existing terminal or process is modified.
    if unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCSPTLCK, &unlocked) } == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: TIOCGPTPEER takes open flags by value and, on success, returns
    // a new owned descriptor for this master's peer in the same devpts.
    let raw = unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCGPTPEER, libc::O_RDWR | flags) };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: raw is the fresh successful result above; take ownership once.
    let peer = unsafe { File::from_raw_fd(raw) };
    Ok((master, peer))
}

#[cfg(target_os = "linux")]
fn pair_is_terminal(pair: std::io::Result<(std::fs::File, std::fs::File)>) -> bool {
    use std::io::IsTerminal;
    pair.is_ok_and(|(master, peer)| master.is_terminal() && peer.is_terminal())
}
