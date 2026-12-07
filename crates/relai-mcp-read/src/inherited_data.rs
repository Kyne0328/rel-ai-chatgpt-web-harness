//! Plain byte input from the parent over an inherited anonymous local channel.
use super::FD;
use std::{
    io::Read,
    mem::size_of,
    os::{
        fd::{FromRawFd, RawFd},
        unix::net::UnixStream,
    },
};

// Do not wrap the inherited descriptor as a UnixStream until its domain and type
// are known. In particular, a connected Internet socket, a Unix datagram, and an
// ordinary read descriptor are not valid inherited body channels.
fn socket_option(fd: RawFd, option: libc::c_int) -> Option<libc::c_int> {
    let mut value: libc::c_int = 0;
    let size = size_of::<libc::c_int>() as libc::socklen_t;
    let mut len = size;
    // SAFETY: both output pointers refer to live values of the specified sizes.
    let rc = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            option,
            (&raw mut value).cast(),
            &raw mut len,
        )
    };
    (rc == 0 && len == size).then_some(value)
}

pub(super) fn admitted_stream() -> Option<UnixStream> {
    if socket_option(FD, libc::SO_DOMAIN) != Some(libc::AF_UNIX)
        || socket_option(FD, libc::SO_TYPE) != Some(libc::SOCK_STREAM)
    {
        return None;
    }
    // SAFETY: descriptor 3 is an open Unix stream socket, inherited by this
    // single-threaded process. Only this branch takes ownership; no open/connect.
    let stream = unsafe { UnixStream::from_raw_fd(FD) };
    (stream.local_addr().ok()?.is_unnamed() && stream.peer_addr().ok()?.is_unnamed())
        .then_some(stream)
}

/// Caller has validated the requested length against its operation's cap.
pub(super) fn read_exact_end(input: impl Read, len: usize) -> Option<Vec<u8>> {
    let mut bytes = vec![0; len];
    let mut input = input;
    input.read_exact(&mut bytes).ok()?;
    // Require write-side EOF; trailing data is neither accepted nor drained.
    if input.read(&mut [0; 1]).ok()? != 0 {
        return None;
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;
    #[test]
    fn socketpair_matches_node_channel_kind_and_datagram_is_distinct() {
        let (input, _other) = UnixStream::pair().unwrap();
        assert_eq!(
            socket_option(input.as_raw_fd(), libc::SO_DOMAIN),
            Some(libc::AF_UNIX)
        );
        assert_eq!(
            socket_option(input.as_raw_fd(), libc::SO_TYPE),
            Some(libc::SOCK_STREAM)
        );
        assert!(
            input.local_addr().unwrap().is_unnamed() && input.peer_addr().unwrap().is_unnamed()
        );
        let (dg, _other_dg) = std::os::unix::net::UnixDatagram::pair().unwrap();
        assert_ne!(
            socket_option(dg.as_raw_fd(), libc::SO_TYPE),
            Some(libc::SOCK_STREAM)
        );
    }
}
