//! Detached Linux fixed-role Analytics observer launch. No ambient path lookup,
//! sockets to the network, profile override, or database connection in the parent.
#![cfg(target_os = "linux")]
#![deny(unsafe_op_in_unsafe_fn)]
mod batch;
#[allow(dead_code)]
mod wire;
mod worker;
use rustix::fs::{Mode, OFlags, openat};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io,
    net::Shutdown,
    num::NonZeroU64,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{
            fs::{FileExt, MetadataExt},
            net::UnixStream,
            process::CommandExt,
        },
    },
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use wire::{Month, Request, response};

const WIRE: i32 = 201;
const ROOT: i32 = 202;
const DB: i32 = 203;
const ROLE: &str = "relai-analytics-reader";
const BATCH_ROLE: &str = "--owned-child-batch";
const MAX_EXE: u64 = 32 * 1024 * 1024;
const REQUEST_LIFETIME: Duration = Duration::from_secs(5);
fn reject() -> io::Error {
    io::Error::other("Local Analytics unavailable.")
}
fn need(condition: bool) -> io::Result<()> {
    if condition { Ok(()) } else { Err(reject()) }
}

/// A lossless private answer in caller-provided order. Unavailable never
/// contains a partial payload and must not be rendered as empty months.
#[derive(Debug, PartialEq, Eq)]
pub enum OrderedMonthBatch {
    Complete(Vec<String>),
    Unavailable,
}

/// Uses only the fixed descriptor held by the trusted package layout. The caller
/// must use the release pin, not one supplied by profile state or a renderer.
pub struct Reader(File, std::fs::Metadata);
impl Reader {
    pub fn verify(layout_bin: &File, pin: [u8; 32]) -> io::Result<Self> {
        let owned = openat(
            layout_bin,
            ROLE,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        let f = File::from(owned);
        let m = f.metadata()?;
        need(
            m.is_file()
                && m.nlink() == 1
                && m.mode() & 0o6022 == 0
                && m.mode() & 0o100 != 0
                && (m.uid() == 0 || m.uid() == rustix::process::geteuid().as_raw())
                && (64..=MAX_EXE).contains(&m.len()),
        )?;
        let mut out = [0u8; 65536];
        let mut h = Sha256::new();
        let mut off = 0u64;
        while off < m.len() {
            let n = (m.len() - off).min(out.len() as u64) as usize;
            f.read_exact_at(&mut out[..n], off)?;
            if off == 0 {
                need(out[..4] == *b"\x7fELF")?;
            }
            h.update(&out[..n]);
            off += n as u64;
        }
        let n = f.metadata()?;
        need(identity(&m) == identity(&n) && <[u8; 32]>::from(h.finalize()) == pin)?;
        Ok(Self(f, n))
    }

    /// The native/service owner supplies already held exact default state
    /// descriptors; this API never resolves a state directory or DB path.
    /// Call only from a background worker and discard results when ownership
    /// or the Dashboard navigation generation changes during the call.
    pub fn read_month(
        &self,
        root: &File,
        db: &File,
        id: NonZeroU64,
        month: &str,
    ) -> io::Result<Option<String>> {
        need(identity(&self.0.metadata()?) == identity(&self.1))?;
        let q = Request {
            id,
            month: Month::new(month.as_bytes()).ok_or_else(reject)?,
        };
        let (mut parent, child) = UnixStream::pair()?;
        parent.set_read_timeout(Some(worker::IO_LIMIT))?;
        parent.set_write_timeout(Some(worker::IO_LIMIT))?;
        let trio = [above(&child)?, above(root)?, above(db)?];
        let raw = trio.each_ref().map(AsRawFd::as_raw_fd);
        let mut c = Command::new(format!("/proc/self/fd/{}", self.0.as_raw_fd()));
        c.arg("--owned-child")
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // SAFETY: post-fork only direct async-signal-safe syscalls. Source
        // descriptors are valid, distinct and cannot alias the targets.
        unsafe {
            c.pre_exec(move || {
                if libc::syscall(
                    libc::SYS_close_range,
                    3u32,
                    u32::MAX,
                    libc::CLOSE_RANGE_CLOEXEC,
                ) < 0
                {
                    return Err(io::Error::last_os_error());
                }
                for (source, target) in raw.into_iter().zip([WIRE, ROOT, DB]) {
                    if libc::dup2(source, target) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        let mut process = Reap(c.spawn()?);
        drop(trio);
        drop(child);
        let until = Instant::now() + REQUEST_LIFETIME;
        q.write(&mut parent)?;
        parent.shutdown(Shutdown::Write)?;
        let answer = response(&mut parent, q)?;
        loop {
            if let Some(status) = process.0.try_wait()? {
                need(status.success())?;
                return Ok(answer.map(|x| x.as_text().to_owned()));
            }
            need(Instant::now() < until)?;
            std::thread::sleep(Duration::from_millis(8));
        }
    }
    /// The owner supplies already held source descriptors (no path discovery).
    /// Exactly one authenticated child provides one bounded SQLite snapshot.
    /// Empty/invalid/duplicate/>8 lists are errors before process launch.
    /// Do not retry or interpret unavailable as a monthly observation.
    pub fn read_months(
        &self,
        root: &File,
        db: &File,
        id: NonZeroU64,
        months: &[&str],
    ) -> io::Result<OrderedMonthBatch> {
        let q = batch::Selection::new(id, months)?;
        need(identity(&self.0.metadata()?) == identity(&self.1))?;
        let (mut parent, child) = UnixStream::pair()?;
        parent.set_read_timeout(Some(worker::IO_LIMIT))?;
        parent.set_write_timeout(Some(worker::IO_LIMIT))?;
        let trio = [above(&child)?, above(root)?, above(db)?];
        let raw = trio.each_ref().map(AsRawFd::as_raw_fd);
        let mut c = Command::new(format!("/proc/self/fd/{}", self.0.as_raw_fd()));
        c.arg(BATCH_ROLE)
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // SAFETY: post-fork only direct async-signal-safe syscalls. Source
        // descriptors are valid, distinct and cannot alias the targets.
        unsafe {
            c.pre_exec(move || {
                if libc::syscall(
                    libc::SYS_close_range,
                    3u32,
                    u32::MAX,
                    libc::CLOSE_RANGE_CLOEXEC,
                ) < 0
                {
                    return Err(io::Error::last_os_error());
                }
                for (source, target) in raw.into_iter().zip([WIRE, ROOT, DB]) {
                    if libc::dup2(source, target) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        let mut process = Reap(c.spawn()?);
        drop(trio);
        drop(child);
        let until = Instant::now() + REQUEST_LIFETIME;
        q.write(&mut parent)?;
        parent.shutdown(Shutdown::Write)?;
        let answer = q.response(&mut parent)?;
        loop {
            if let Some(status) = process.0.try_wait()? {
                need(status.success())?;
                return Ok(answer);
            }
            need(Instant::now() < until)?;
            std::thread::sleep(Duration::from_millis(8));
        }
    }
}
fn identity(m: &std::fs::Metadata) -> (u64, u64, u64, i64, i64, i64, i64, u32, u32) {
    (
        m.dev(),
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
        m.uid(),
        m.mode(),
    )
}
fn above(x: &impl AsRawFd) -> io::Result<OwnedFd> {
    // SAFETY: fcntl either returns an owned duplicate or fails.
    let fd = unsafe { libc::fcntl(x.as_raw_fd(), libc::F_DUPFD_CLOEXEC, DB + 1) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}
struct Reap(Child);
impl Drop for Reap {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}
/// Bootstraps the packaged observer role. No arguments may pass any state
/// information; separate fixed roles select finite RAL1/RAL2 or RAB1/RAB2.
pub fn run_private_observer() -> io::Result<()> {
    let mut args = std::env::args_os();
    let _ = args.next();
    let role = args.next().ok_or_else(reject)?;
    need(
        (role == "--owned-child" || role == BATCH_ROLE)
            && args.next().is_none()
            && std::env::vars_os().next().is_none(),
    )?;
    need([WIRE, ROOT, DB].into_iter().all(|fd| {
        // SAFETY: nonmutating integer operations on fixed numeric candidates.
        unsafe { libc::fcntl(fd, libc::F_GETFD) >= 0 }
    }))?;
    // SAFETY: fixed, distinct, currently open descriptors in this worker; owned
    // on process entry and never shared with another Rust owner in this role.
    let (peer, root, db) = unsafe {
        (
            UnixStream::from_raw_fd(WIRE),
            File::from_raw_fd(ROOT),
            File::from_raw_fd(DB),
        )
    };
    need(peer.peer_addr().is_ok() && root.metadata()?.is_dir() && db.metadata()?.is_file())?;
    if role == BATCH_ROLE {
        worker::serve_batch(peer, root, db)
    } else {
        worker::serve_one(peer, root, db)
    }
}
