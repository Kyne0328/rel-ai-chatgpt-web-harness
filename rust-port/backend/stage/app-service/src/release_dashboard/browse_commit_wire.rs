//! One bounded path-free commit/ack in front of any real Browse protocol.
//! Only the already adopted binding stream can call this decoder. The mate
//! streams remain silent and checked throughout. No permission is delegated.
use super::browse_bootstrap::BoundDashboard;
use std::{
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    time::Instant,
};

const LENGTH: usize = 36;
const TAG: &[u8; 4] = b"RFS1";
const ACK: &[u8] = b"RFS1\x01";

pub(super) struct CommitReader {
    input: [u8; LENGTH],
    filled: usize,
    bound: Option<BoundDashboard>,
}

impl Default for CommitReader {
    fn default() -> Self {
        Self {
            input: [0; LENGTH],
            filled: 0,
            bound: None,
        }
    }
}

impl CommitReader {
    pub(super) fn take_bound(&mut self) -> Option<BoundDashboard> { self.bound.take() }

    // Scope prior to any actual commands. After receipt this detached stage
    // intentionally continues to refuse all further input.
    pub(super) fn tick(
        &mut self,
        stream: &mut UnixStream,
        now: Instant,
        session: &mut super::Session,
    ) -> bool {
        if let Some(bound) = &self.bound {
            return bound.current(now, session.cookie) && stream_idle(stream);
        }
        let read = stream.read(&mut self.input[self.filled..]);
        match read {
            Ok(0) => return false,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                return self.filled == 0
                    || session
                        .native_anchor
                        .as_ref()
                        .is_some_and(|a| a.commit_window_open(now));
            }
            Err(_) => return false,
            Ok(n) => self.filled += n,
        }

        if !session
            .native_anchor
            .as_ref()
            .is_some_and(|a| a.commit_window_open(now))
            || self.input[..self.filled.min(TAG.len())] != TAG[..self.filled.min(TAG.len())]
        {
            return false;
        }
        if self.filled < LENGTH {
            return true;
        }

        let candidate = std::str::from_utf8(&self.input[TAG.len()..])
            .ok()
            .and_then(|marker| {
                session
                    .native_anchor
                    .as_mut()
                    .and_then(|anchor| anchor.take_private_commit(marker, now, session.cookie))
            });
        self.input.fill(0);
        self.filled = 0;
        let Some(bound) = candidate else {
            return false;
        };
        // Trailing or queued bytes before acknowledgement are not commands.
        // A partial ACK is not meaningful: drop the whole transport.
        if !stream_idle(stream) || stream.write(ACK).ok() != Some(ACK.len()) {
            return false;
        }
        bound.publish_setup_binding();
        self.bound = Some(bound);
        true
    }
}

impl Drop for CommitReader {
    fn drop(&mut self) {
        self.input.fill(0);
    }
}

pub(super) fn stream_idle(stream: &UnixStream) -> bool {
    use std::os::fd::AsRawFd;
    let mut item = libc::pollfd {
        fd: stream.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one live initialized pollfd, nonblocking timeout.
    (unsafe { libc::poll(&mut item, 1, 0) }) == 0
}
