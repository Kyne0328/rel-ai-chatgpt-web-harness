//! Detached WIP: Linux only. RFM1 transport after the *existing* RFS1 document
//! commit. No GTK, config, path from messages, launcher flags, or app wiring.
//! Only already owned launcher endpoints can enter either role.
#![cfg(target_os = "linux")]
use std::{
    ffi::c_void,
    fs::{self, File},
    io::{self, PipeReader, PipeWriter, pipe},
    mem::{self, MaybeUninit},
    num::NonZeroU64,
    os::{
        fd::{AsFd, AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::{ffi::OsStrExt, net::UnixStream},
    },
    ptr,
};
pub const FRAME: usize = 53;
const CONTROL: usize = 256;
const HELLO: u8 = 0;
const ATTACH: u8 = 1;
const ATTACHED: u8 = 2;
// Linux UAPI SCM_PIDFD is descriptor-bearing too when SO_PASSPIDFD
// was enabled. We never request it and always reject+close it.
const SCM_PIDFD: libc::c_int = 0x04;
type N = NonZeroU64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub document: N,
    pub modal: N,
    pub nonce: [u8; 16],
    pub generation: [u8; 16],
}
impl Key {
    fn new(document: N, modal: N, nonce: [u8; 16], prefix: [u8; 8]) -> Option<Self> {
        if nonce == [0; 16] || prefix == [0; 8] {
            return None;
        }
        let mut generation = [0; 16];
        generation[..8].copy_from_slice(&prefix);
        generation[8..].copy_from_slice(&modal.get().to_le_bytes());
        Some(Self {
            document,
            modal,
            nonce,
            generation,
        })
    }
}
fn wire(
    tag: u8,
    document: N,
    modal: Option<N>,
    nonce: [u8; 16],
    generation: [u8; 16],
) -> [u8; FRAME] {
    let mut b = [0; FRAME];
    b[..4].copy_from_slice(b"RFM1");
    b[4] = tag;
    b[5..13].copy_from_slice(&document.get().to_le_bytes());
    b[13..21].copy_from_slice(&modal.map_or(0, N::get).to_le_bytes());
    b[21..37].copy_from_slice(&nonce);
    b[37..].copy_from_slice(&generation);
    b
}
fn hello(document: N, prefix: [u8; 8]) -> [u8; FRAME] {
    let mut g = [0; 16];
    g[..8].copy_from_slice(&prefix);
    wire(HELLO, document, None, [0; 16], g)
}
fn encode(tag: u8, k: Key) -> [u8; FRAME] {
    wire(tag, k.document, Some(k.modal), k.nonce, k.generation)
}
fn decode(tag: u8, doc: N, prefix: [u8; 8], b: &[u8; FRAME]) -> Option<Key> {
    let modal = N::new(u64::from_le_bytes(b[13..21].try_into().ok()?))?;
    let k = Key::new(doc, modal, b[21..37].try_into().ok()?, prefix)?;
    (*b == encode(tag, k)).then_some(k)
}
fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
fn closed() -> io::Error {
    io::ErrorKind::BrokenPipe.into()
}
fn last() -> io::Error {
    io::Error::last_os_error()
}
fn transient(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

#[repr(C)]
union Ancillary {
    alignment: MaybeUninit<libc::cmsghdr>,
    bytes: [u8; CONTROL],
}
impl Ancillary {
    fn new() -> Self {
        Self {
            bytes: [0; CONTROL],
        }
    }
    fn base(&mut self) -> *mut u8 {
        ptr::addr_of_mut!(self.bytes).cast()
    }
}

fn msg(data: &mut [u8], iov: &mut libc::iovec) -> libc::msghdr {
    *iov = libc::iovec {
        iov_base: data.as_mut_ptr().cast(),
        iov_len: data.len(),
    };
    // SAFETY: Linux msghdr consists of pointer/integer fields where zeros
    // mean no address, payload vector, ancillary, or receive flags.
    let mut hdr: libc::msghdr = unsafe { mem::zeroed() };
    hdr.msg_iov = iov;
    hdr.msg_iovlen = 1;
    hdr
}
fn transmit(fd: RawFd, payload: &[u8], rights: &[RawFd]) -> io::Result<bool> {
    let mut data = payload.to_vec();
    let mut iov = libc::iovec {
        iov_base: ptr::null_mut(),
        iov_len: 0,
    };
    let mut m = msg(&mut data, &mut iov);
    let mut c = Ancillary::new();
    if !rights.is_empty() {
        let n = mem::size_of_val(rights);
        if n > CONTROL - mem::size_of::<libc::cmsghdr>() {
            return Err(invalid());
        }
        // SAFETY: local initialized/aligned control and payload arrays;
        // lengths are bounded. No caller-supplied pointer is dereferenced.
        unsafe {
            m.msg_control = c.base().cast();
            m.msg_controllen = libc::CMSG_SPACE(n as u32) as usize;
            if m.msg_controllen > CONTROL {
                return Err(invalid());
            }
            let h = libc::CMSG_FIRSTHDR(&m);
            if h.is_null() {
                return Err(invalid());
            }
            (*h).cmsg_level = libc::SOL_SOCKET;
            (*h).cmsg_type = libc::SCM_RIGHTS;
            (*h).cmsg_len = libc::CMSG_LEN(n as u32) as usize;
            ptr::copy_nonoverlapping(rights.as_ptr().cast::<u8>(), libc::CMSG_DATA(h), n);
        }
    }
    // SAFETY: initialized vectors live for the duration of the call.
    let n = unsafe { libc::sendmsg(fd, &m, libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL) };
    match n {
        n if n == payload.len() as isize => Ok(true),
        n if n < 0 => {
            let e = last();
            if transient(&e) { Ok(false) } else { Err(e) }
        }
        _ => Err(invalid()), // never continue a partial/split seqpacket
    }
}

struct RawPacket {
    bytes: [u8; FRAME],
    rights: Vec<OwnedFd>,
}
fn receive(fd: RawFd, want: usize) -> io::Result<Option<RawPacket>> {
    let mut data = [0; FRAME + 1];
    let mut control = Ancillary::new();
    let mut iov = libc::iovec {
        iov_base: ptr::null_mut(),
        iov_len: 0,
    };
    let mut m = msg(&mut data, &mut iov);
    m.msg_control = control.base().cast();
    m.msg_controllen = CONTROL;
    // SAFETY: allocated native buffers above. Flags atomically secure
    // installed descriptors before any other native thread can exec.
    let n = unsafe { libc::recvmsg(fd, &mut m, libc::MSG_DONTWAIT | libc::MSG_CMSG_CLOEXEC) };
    if n < 0 {
        let e = last();
        return if transient(&e) { Ok(None) } else { Err(e) };
    }
    // Harvest kernel-installed rights BEFORE rejecting payload or truncation.
    // Linux drops rights that did not fit the ancillary buffer. Those that
    // fitted are owned here even when the whole record will be denied.
    let (rights, valid) = unsafe { harvest(control.base(), m.msg_controllen.min(CONTROL), want) };
    if m.msg_flags & (libc::MSG_TRUNC | libc::MSG_CTRUNC) != 0
        || m.msg_controllen > CONTROL
        || !valid
    {
        return Err(invalid());
    }
    if n == 0 {
        return Err(closed());
    }
    if n as usize != FRAME {
        return Err(invalid());
    }
    let bytes = data[..FRAME].try_into().unwrap();
    Ok(Some(RawPacket { bytes, rights }))
}

/// Kernel wrote this bounded buffer. Treat an unknown/extra ancillary item
/// as invalid, but still walk all readable entries and take every right.
unsafe fn harvest(base: *mut u8, len: usize, want: usize) -> (Vec<OwnedFd>, bool) {
    let mut rights = Vec::with_capacity(4);
    let mut ok = true;
    let mut count = 0;
    let mut off = 0;
    // SAFETY: fixed C layout for this pinned Linux libc target.
    let header = unsafe { libc::CMSG_LEN(0) } as usize;
    while len - off >= header {
        // SAFETY: byte count covers complete header; no Rust reference aliases kernel memory.
        let h = unsafe { base.add(off).cast::<libc::cmsghdr>().read_unaligned() };
        if h.cmsg_len < header || h.cmsg_len > len - off {
            ok = false;
            break;
        }
        let data = h.cmsg_len - header;
        if h.cmsg_level == libc::SOL_SOCKET && matches!(h.cmsg_type, libc::SCM_RIGHTS | SCM_PIDFD) {
            if h.cmsg_type == libc::SCM_RIGHTS {
                count += 1;
            } else {
                ok = false;
            }
            let width = mem::size_of::<RawFd>();
            if data % width != 0 {
                ok = false;
            }
            for at in 0..data / width {
                // SAFETY: installed descriptor word lies inside this CMSG.
                let raw = unsafe {
                    base.add(off + header + at * width)
                        .cast::<RawFd>()
                        .read_unaligned()
                };
                if raw < 0 || rights.iter().any(|r: &OwnedFd| r.as_raw_fd() == raw) {
                    ok = false;
                } else {
                    // SAFETY: recvmsg installed a distinct owned FD in this
                    // process, now transferred to the one RAII cleanup path.
                    rights.push(unsafe { OwnedFd::from_raw_fd(raw) });
                }
            }
        } else {
            ok = false;
        }
        // SAFETY: bounded CMSG byte length as validated above.
        let step = unsafe { libc::CMSG_SPACE(data as u32) } as usize;
        if step == 0 {
            ok = false;
            break;
        }
        if step > len - off {
            break;
        } // trailing native alignment padding optional
        off += step;
    }
    let valid =
        ok && count == usize::from(want != 0) && rights.len() == want && (want != 0 || len == 0);
    (rights, valid)
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Identity(libc::dev_t, libc::ino_t);
fn identity(fd: RawFd, mode: libc::mode_t) -> io::Result<Identity> {
    let mut st = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: valid destination, fstat initializes it only on success.
    if unsafe { libc::fstat(fd, st.as_mut_ptr()) } != 0 {
        return Err(last());
    }
    let st = unsafe { st.assume_init() };
    if st.st_mode & libc::S_IFMT != mode || st.st_ino == 0 {
        return Err(invalid());
    }
    Ok(Identity(st.st_dev, st.st_ino))
}
fn flags(fd: RawFd, op: libc::c_int) -> io::Result<libc::c_int> {
    // SAFETY: F_GETFD/F_GETFL have no third argument.
    let n = unsafe { libc::fcntl(fd, op) };
    if n < 0 { Err(last()) } else { Ok(n) }
}
fn nonblocking(fd: RawFd) -> io::Result<()> {
    let current = flags(fd, libc::F_GETFL)?;
    // SAFETY: fixed valid request/bit flags for this owned handle.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, current | libc::O_NONBLOCK) } < 0 {
        Err(last())
    } else {
        Ok(())
    }
}
fn fd_mode(fd: RawFd, access: libc::c_int) -> io::Result<()> {
    let status = flags(fd, libc::F_GETFL)?;
    if flags(fd, libc::F_GETFD)? & libc::FD_CLOEXEC == 0
        || status & libc::O_NONBLOCK == 0
        || status & libc::O_ACCMODE != access
    {
        return Err(invalid());
    }
    Ok(())
}
fn pipe_role(fd: RawFd, access: libc::c_int) -> io::Result<Identity> {
    fd_mode(fd, access)?;
    let id = identity(fd, libc::S_IFIFO)?;
    // This reads only the kernel-owned proc FD link, never opens its target
    // and never sees a selected workspace. Named/unlinked FIFOs are invalid.
    let link = fs::read_link(format!("/proc/self/fd/{fd}"))?;
    let expected = format!("pipe:[{}]", id.1);
    if link.as_os_str().as_bytes() != expected.as_bytes() {
        return Err(invalid());
    }
    Ok(id)
}
fn opt<T: Copy>(fd: RawFd, key: libc::c_int) -> io::Result<T> {
    let mut n: libc::socklen_t = mem::size_of::<T>() as libc::socklen_t;
    let mut dst = MaybeUninit::<T>::uninit();
    // SAFETY: each caller provides the Linux C type for this specific option.
    if unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            key,
            dst.as_mut_ptr().cast::<c_void>(),
            &mut n,
        )
    } != 0
    {
        return Err(last());
    }
    if n as usize != mem::size_of::<T>() {
        return Err(invalid());
    }
    // SAFETY: getsockopt succeeded and initialized the exact C object size.
    Ok(unsafe { dst.assume_init() })
}
fn unnamed_unix(fd: RawFd, peer: bool) -> io::Result<()> {
    let mut len = mem::size_of::<libc::sockaddr_un>() as libc::socklen_t;
    let mut address: libc::sockaddr_un = unsafe { mem::zeroed() };
    let dst = ptr::addr_of_mut!(address).cast::<libc::sockaddr>();
    // SAFETY: addr+len back a fixed initialized Unix socket address.
    let n = unsafe {
        if peer {
            libc::getpeername(fd, dst, &mut len)
        } else {
            libc::getsockname(fd, dst, &mut len)
        }
    };
    if n != 0 {
        return Err(last());
    }
    if len as usize != mem::size_of::<libc::sa_family_t>()
        || address.sun_family != libc::AF_UNIX as libc::sa_family_t
    {
        return Err(invalid());
    }
    Ok(())
}
fn socket_role(fd: RawFd, kind: libc::c_int) -> io::Result<Identity> {
    fd_mode(fd, libc::O_RDWR)?;
    let id = identity(fd, libc::S_IFSOCK)?;
    if opt::<libc::c_int>(fd, libc::SO_DOMAIN)? != libc::AF_UNIX
        || opt::<libc::c_int>(fd, libc::SO_TYPE)? != kind
        || opt::<libc::c_int>(fd, libc::SO_ACCEPTCONN)? != 0
    {
        return Err(invalid());
    }
    unnamed_unix(fd, false)?;
    unnamed_unix(fd, true)?;
    let peer = opt::<libc::ucred>(fd, libc::SO_PEERCRED)?;
    // Secondary defensive check only. Its PID need not be the post-exec
    // child of a launcher socketpair; the authentic provenance comes from
    // the exact typed launch owner, not this public kernel credential.
    if peer.pid <= 0 || peer.uid != unsafe { libc::geteuid() } {
        return Err(invalid());
    }
    Ok(id)
}

fn quiet(read: &[RawFd], writes: &[RawFd]) -> io::Result<()> {
    let mut fds = read
        .iter()
        .map(|fd| libc::pollfd {
            fd: *fd,
            events: libc::POLLIN,
            revents: 0,
        })
        .chain(writes.iter().map(|fd| libc::pollfd {
            fd: *fd,
            events: 0,
            revents: 0,
        }))
        .collect::<Vec<_>>();
    // SAFETY: initialized bounded pollfd storage; zero deadline.
    match unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, 0) } {
        0 => Ok(()),
        n if n < 0 => Err(last()),
        _ => Err(invalid()),
    }
}

pub struct HostEnds {
    pub arm: UnixStream,
    pub requests: PipeReader,
    pub replies: PipeWriter,
}
pub struct ServiceEnds {
    pub arm: UnixStream,
    pub requests: File,
    pub replies: File,
}
impl HostEnds {
    fn check(&self) -> io::Result<()> {
        roles(
            self.arm.as_raw_fd(),
            self.replies.as_raw_fd(),
            self.requests.as_raw_fd(),
        )?;
        quiet(
            &[self.arm.as_raw_fd(), self.requests.as_raw_fd()],
            &[self.replies.as_raw_fd()],
        )
    }
}
impl ServiceEnds {
    fn check(&self) -> io::Result<()> {
        roles(
            self.arm.as_raw_fd(),
            self.requests.as_raw_fd(),
            self.replies.as_raw_fd(),
        )?;
        quiet(
            &[self.arm.as_raw_fd(), self.replies.as_raw_fd()],
            &[self.requests.as_raw_fd()],
        )
    }
    fn adopt(rights: Vec<OwnedFd>) -> io::Result<Self> {
        let [arm, request, reply]: [OwnedFd; 3] = rights.try_into().map_err(|_| invalid())?;
        roles(arm.as_raw_fd(), request.as_raw_fd(), reply.as_raw_fd())?;
        quiet(
            &[arm.as_raw_fd(), reply.as_raw_fd()],
            &[request.as_raw_fd()],
        )?;
        Ok(Self {
            arm: arm.into(),
            requests: request.into(),
            replies: reply.into(),
        })
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct RoleProof {
    arm: Identity,
    write: Identity,
    read: Identity,
}
impl RoleProof {
    fn overlaps(self, prior: Self) -> bool {
        self.arm == prior.arm
            || [self.write, self.read]
                .iter()
                .any(|end| *end == prior.write || *end == prior.read)
    }
}
fn roles(arm: RawFd, write: RawFd, read: RawFd) -> io::Result<RoleProof> {
    let proof = RoleProof {
        arm: socket_role(arm, libc::SOCK_STREAM)?,
        write: pipe_role(write, libc::O_WRONLY)?,
        read: pipe_role(read, libc::O_RDONLY)?,
    };
    if proof.write == proof.read {
        return Err(invalid());
    }
    Ok(proof)
}

/// Always new OS identities. Child-facing roles are deliberately kept
/// private until the sender transfers them in its one atomic record.
fn fresh() -> io::Result<(HostEnds, ServiceEnds)> {
    let (arm, child_arm) = UnixStream::pair()?;
    arm.set_nonblocking(true)?;
    child_arm.set_nonblocking(true)?;
    let (requests, child_requests) = pipe()?;
    let (child_replies, replies) = pipe()?;
    for fd in [
        requests.as_fd(),
        child_requests.as_fd(),
        child_replies.as_fd(),
        replies.as_fd(),
    ] {
        nonblocking(fd.as_raw_fd())?;
    }
    let out = HostEnds {
        arm,
        requests,
        replies,
    };
    let child = ServiceEnds {
        arm: child_arm,
        requests: File::from(OwnedFd::from(child_requests)),
        replies: File::from(OwnedFd::from(child_replies)),
    };
    out.check()?;
    child.check()?;
    Ok((out, child))
}

/// Launcher may create these exact peers before exec and pass *one* end
/// under its independent closed allowlist. No argv plumbing in this stage.
pub fn socketpair() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [-1; 2];
    // SAFETY: two-element output buffer; fixed Linux socket domain/type.
    if unsafe {
        libc::socketpair(
            libc::AF_UNIX,
            libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            0,
            fds.as_mut_ptr(),
        )
    } != 0
    {
        return Err(last());
    }
    // SAFETY: success allocated both distinct live owned FDs.
    let [one, two] = fds.map(|fd| unsafe { OwnedFd::from_raw_fd(fd) });
    socket_role(one.as_raw_fd(), libc::SOCK_SEQPACKET)?;
    socket_role(two.as_raw_fd(), libc::SOCK_SEQPACKET)?;
    Ok((one, two))
}
struct Control {
    socket: Option<OwnedFd>,
}
impl Control {
    fn new(owned: OwnedFd) -> io::Result<Self> {
        socket_role(owned.as_raw_fd(), libc::SOCK_SEQPACKET)?;
        Ok(Self {
            socket: Some(owned),
        })
    }
    fn fd(&self) -> io::Result<RawFd> {
        self.socket
            .as_ref()
            .map(AsRawFd::as_raw_fd)
            .ok_or_else(closed)
    }
    fn close(&mut self) {
        self.socket.take();
    }
    fn take(&self, rights: usize) -> io::Result<Option<RawPacket>> {
        receive(self.fd()?, rights)
    }
    fn send(&self, bytes: &[u8; FRAME], rights: &[RawFd]) -> io::Result<bool> {
        transmit(self.fd()?, bytes, rights)
    }
    fn idle(&self) -> io::Result<()> {
        quiet(&[self.fd()?], &[])
    }
}

struct Pending {
    key: Key,
    host: HostEnds,
    service: Option<ServiceEnds>,
}

pub struct HostRotation {
    control: Control,
    document: N,
    prefix: Option<[u8; 8]>,
    last_modal: u64,
    pending: Option<Pending>,
    active: Option<Key>,
}
impl HostRotation {
    /// Only for the launch-owned peer of the exact verified committed view,
    /// after RFS1. An arbitrary structurally valid Unix FD is not authority.
    pub fn from_committed_owned(owned: OwnedFd, document: N) -> io::Result<Self> {
        Ok(Self {
            control: Control::new(owned)?,
            document,
            prefix: None,
            last_modal: 0,
            pending: None,
            active: None,
        })
    }
    pub fn poll_hello(&mut self) -> io::Result<Option<[u8; 8]>> {
        let r = (|| {
            if self.prefix.is_some() {
                return Err(invalid());
            }
            let Some(p) = self.control.take(0)? else {
                return Ok(None);
            };
            let pre: [u8; 8] = p.bytes[37..45].try_into().unwrap();
            if pre == [0; 8] || p.bytes != hello(self.document, pre) {
                return Err(invalid());
            }
            self.control.idle()?;
            self.prefix = Some(pre);
            Ok(Some(pre))
        })();
        self.close_if_failed(r)
    }
    pub fn prepare(&mut self, modal: N, nonce: [u8; 16]) -> io::Result<Key> {
        let r = (|| {
            let prefix = self.prefix.ok_or_else(invalid)?;
            if self.pending.is_some() || self.active.is_some() || modal.get() <= self.last_modal {
                return Err(invalid());
            }
            self.control.idle()?;
            let key = Key::new(self.document, modal, nonce, prefix).ok_or_else(invalid)?;
            let (host, service) = fresh()?;
            self.last_modal = modal.get();
            self.pending = Some(Pending {
                key,
                host,
                service: Some(service),
            });
            Ok(key)
        })();
        self.close_if_failed(r)
    }
    /// Repeated calls while would-block keep the owned transfer bundle
    /// intact. After a successful send, local copies of *child* ends drop.
    pub fn poll_send(&mut self) -> io::Result<bool> {
        let r = (|| {
            let p = self.pending.as_mut().ok_or_else(invalid)?;
            let Some(child) = p.service.as_ref() else {
                return Ok(true);
            };
            self.control.idle()?;
            p.host.check()?;
            child.check()?;
            let rights = [
                child.arm.as_raw_fd(),
                child.requests.as_raw_fd(),
                child.replies.as_raw_fd(),
            ];
            if self.control.send(&encode(ATTACH, p.key), &rights)? {
                p.service.take();
                Ok(true)
            } else {
                Ok(false)
            }
        })();
        self.close_if_failed(r)
    }
    /// Local provisional cleanup after a confirmed EAGAIN/no transfer.
    /// Once a packet was sent, use exact ATTACHED then normal RFB Retire.
    pub fn abandon_unsent(&mut self, key: Key) -> io::Result<()> {
        let r = (|| {
            if !self
                .pending
                .as_ref()
                .is_some_and(|p| p.key == key && p.service.is_some())
            {
                return Err(invalid());
            }
            self.control.idle()?;
            self.pending.take();
            Ok(())
        })();
        self.close_if_failed(r)
    }
    pub fn poll_attached(&mut self) -> io::Result<Option<(Key, HostEnds)>> {
        let r = (|| {
            let p = self.pending.as_ref().ok_or_else(invalid)?;
            if p.service.is_some() {
                return Err(invalid());
            }
            let Some(packet) = self.control.take(0)? else {
                return Ok(None);
            };
            if packet.bytes != encode(ATTACHED, p.key) {
                return Err(invalid());
            }
            self.control.idle()?;
            let p = self.pending.take().unwrap();
            p.host.check()?;
            self.active = Some(p.key);
            Ok(Some((p.key, p.host)))
        })();
        self.close_if_failed(r)
    }
    pub fn idle_check(&mut self) -> io::Result<()> {
        let r = self.control.idle();
        self.close_if_failed(r)
    }
    /// Call only after the real RFB1 RETIRED and disposal of every native
    /// callback/old HostEnds. This is not authorization or a time-based reset.
    pub fn retired_after_barrier(&mut self, key: Key) -> io::Result<()> {
        let r = (|| {
            if self.active != Some(key) {
                return Err(invalid());
            }
            self.control.idle()?;
            self.active = None;
            Ok(())
        })();
        self.close_if_failed(r)
    }
    pub fn close(&mut self) {
        self.control.close();
        self.pending.take();
        self.active = None;
    }
    fn close_if_failed<T>(&mut self, result: io::Result<T>) -> io::Result<T> {
        if result.is_err() {
            self.close();
        }
        result
    }
}

pub struct ServiceRotation {
    control: Control,
    document: N,
    prefix: [u8; 8],
    sent_hello: bool,
    last_modal: u64,
    old_roles: Option<RoleProof>,
    pre_ack: Option<(Key, ServiceEnds)>,
    active: Option<Key>,
}
impl ServiceRotation {
    /// Only after RFS1 committed this exact owner/session. Prefix must be
    /// freshly generated by that trusted owner service; no peer input.
    pub fn from_committed_owned(owned: OwnedFd, document: N, prefix: [u8; 8]) -> io::Result<Self> {
        if prefix == [0; 8] {
            return Err(invalid());
        }
        Ok(Self {
            control: Control::new(owned)?,
            document,
            prefix,
            sent_hello: false,
            last_modal: 0,
            old_roles: None,
            pre_ack: None,
            active: None,
        })
    }
    pub fn poll_send_hello(&mut self) -> io::Result<bool> {
        let r = (|| {
            if self.sent_hello {
                return Err(invalid());
            }
            self.control.idle()?;
            let sent = self.control.send(&hello(self.document, self.prefix), &[])?;
            if sent {
                self.sent_hello = true;
            }
            Ok(sent)
        })();
        self.close_if_failed(r)
    }
    /// Validate and retain all three descriptors until the exact ACK sends.
    /// Returning this key alone never gives an arm/data capability to callers.
    pub fn poll_attach(&mut self) -> io::Result<Option<Key>> {
        let r = (|| {
            if !self.sent_hello || self.pre_ack.is_some() || self.active.is_some() {
                return Err(invalid());
            }
            let Some(p) = self.control.take(3)? else {
                return Ok(None);
            };
            let key = decode(ATTACH, self.document, self.prefix, &p.bytes).ok_or_else(invalid)?;
            if key.modal.get() <= self.last_modal {
                return Err(invalid());
            }
            self.control.idle()?;
            let ends = ServiceEnds::adopt(p.rights)?;
            let proof = roles(
                ends.arm.as_raw_fd(),
                ends.requests.as_raw_fd(),
                ends.replies.as_raw_fd(),
            )?;
            if self.old_roles.is_some_and(|prior| proof.overlaps(prior)) {
                return Err(invalid());
            }
            self.old_roles = Some(proof);
            self.last_modal = key.modal.get();
            self.pre_ack = Some((key, ends));
            Ok(Some(key))
        })();
        self.close_if_failed(r)
    }

    /// Legal only after adopting the exact current triple. The packet has
    /// no FDs; the actual adopted triple leaves this object only on success.
    pub fn poll_ack(&mut self, expected: Key) -> io::Result<Option<ServiceEnds>> {
        let r = (|| {
            let (key, ends) = self.pre_ack.as_ref().ok_or_else(invalid)?;
            if *key != expected {
                return Err(invalid());
            }
            self.control.idle()?;
            ends.check()?;
            if !self.control.send(&encode(ATTACHED, expected), &[])? {
                return Ok(None);
            }
            self.active = Some(expected);
            Ok(self.pre_ack.take().map(|(_, ends)| ends))
        })();
        self.close_if_failed(r)
    }

    pub fn idle_check(&mut self) -> io::Result<()> {
        let r = self.control.idle();
        self.close_if_failed(r)
    }
    /// Caller must prove actual modal and all pipe/pin/write-permit/outbound
    /// retirement before opening the next transport. This helper has no
    /// access to the service writer or trusted RFB1 retirement barrier.
    pub fn retired_after_barrier(&mut self, key: Key) -> io::Result<()> {
        let r = (|| {
            if self.active != Some(key) {
                return Err(invalid());
            }
            self.control.idle()?;
            self.active = None;
            Ok(())
        })();
        self.close_if_failed(r)
    }
    pub fn close(&mut self) {
        self.control.close();
        self.pre_ack = None;
        self.active = None;
    }
    fn close_if_failed<T>(&mut self, result: io::Result<T>) -> io::Result<T> {
        if result.is_err() {
            self.close();
        }
        result
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use std::{
        ffi::CString,
        io::{Read, Write},
        os::unix::fs::OpenOptionsExt,
    };

    const PREFIX: [u8; 8] = [0xa2; 8];
    fn n(i: u64) -> N {
        N::new(i).unwrap()
    }
    fn setup() -> (HostRotation, ServiceRotation) {
        let (h, s) = socketpair().unwrap();
        let mut host = HostRotation::from_committed_owned(h, n(91)).unwrap();
        let mut service = ServiceRotation::from_committed_owned(s, n(91), PREFIX).unwrap();
        assert!(host.poll_hello().unwrap().is_none());
        assert!(service.poll_send_hello().unwrap());
        assert_eq!(host.poll_hello().unwrap(), Some(PREFIX));
        (host, service)
    }
    fn child_rights(s: &ServiceEnds) -> [RawFd; 3] {
        [
            s.arm.as_raw_fd(),
            s.requests.as_raw_fd(),
            s.replies.as_raw_fd(),
        ]
    }
    fn kernel_fds() -> usize {
        fs::read_dir("/proc/self/fd").unwrap().count()
    }
    fn opt_int(fd: RawFd, option: libc::c_int, value: libc::c_int) -> io::Result<()> {
        let v = ptr::addr_of!(value);
        // SAFETY: initializes the fixed integer argument Linux expects here.
        if unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                option,
                v.cast(),
                mem::size_of_val(&value) as libc::socklen_t,
            )
        } != 0
        {
            Err(last())
        } else {
            Ok(())
        }
    }
    fn unknown_room_send(fd: RawFd, payload: &[u8], rights: &[RawFd]) {
        let mut data = payload.to_vec();
        let mut iov = libc::iovec {
            iov_base: ptr::null_mut(),
            iov_len: 0,
        };
        let mut m = msg(&mut data, &mut iov);
        let n = mem::size_of_val(rights);
        assert!(n <= 2048);
        // Aligned, private test-only over-maximum auxiliary channel packet.
        let mut control = MaybeUninit::<[libc::cmsghdr; 160]>::zeroed();
        unsafe {
            m.msg_control = control.as_mut_ptr().cast();
            m.msg_controllen = libc::CMSG_SPACE(n as u32) as usize;
            assert!(m.msg_controllen <= mem::size_of_val(&control));
            let h = libc::CMSG_FIRSTHDR(&m);
            assert!(!h.is_null());
            (*h).cmsg_level = libc::SOL_SOCKET;
            (*h).cmsg_type = libc::SCM_RIGHTS;
            (*h).cmsg_len = libc::CMSG_LEN(n as u32) as usize;
            ptr::copy_nonoverlapping(rights.as_ptr().cast::<u8>(), libc::CMSG_DATA(h), n);
            assert_eq!(
                libc::sendmsg(fd, &m, libc::MSG_NOSIGNAL),
                payload.len() as isize
            );
        }
    }
    fn read<const N: usize>(r: &mut impl Read) -> [u8; N] {
        let mut b = [0; N];
        r.read_exact(&mut b).unwrap();
        b
    }

    #[test]
    fn real_fresh_three_direction_transfer_and_retirement_allow_one_fresh_next_generation() {
        let count = kernel_fds();
        {
            let (mut h, mut s) = setup();
            let mut last = None;
            for modal in 1..=3 {
                let k = h.prepare(n(modal), [modal as u8; 16]).unwrap();
                if let Some(old) = last {
                    assert_ne!(k.generation, old);
                }
                assert!(h.poll_send().unwrap());
                assert!(h.poll_attached().unwrap().is_none());
                assert!(h.pending.as_ref().unwrap().service.is_none());
                let child = s.poll_attach().unwrap().unwrap();
                assert_eq!(k, child);
                let mut service = s.poll_ack(child).unwrap().unwrap();
                let (observed, mut host) = h.poll_attached().unwrap().unwrap();
                assert_eq!(observed, k);
                service.check().unwrap();
                host.check().unwrap();
                assert_eq!(
                    pipe_role(service.requests.as_raw_fd(), libc::O_WRONLY)
                        .unwrap()
                        .1,
                    pipe_role(host.requests.as_raw_fd(), libc::O_RDONLY)
                        .unwrap()
                        .1
                );
                assert_eq!(
                    pipe_role(service.replies.as_raw_fd(), libc::O_RDONLY)
                        .unwrap()
                        .1,
                    pipe_role(host.replies.as_raw_fd(), libc::O_WRONLY)
                        .unwrap()
                        .1
                );
                service.requests.write_all(b"req").unwrap();
                assert_eq!(read::<3>(&mut host.requests), *b"req");
                host.replies.write_all(b"rpy").unwrap();
                assert_eq!(read::<3>(&mut service.replies), *b"rpy");
                host.arm.write_all(b"ack").unwrap();
                assert_eq!(read::<3>(&mut service.arm), *b"ack");
                service.arm.write_all(b"arm").unwrap();
                assert_eq!(read::<3>(&mut host.arm), *b"arm");
                drop(service);
                assert_eq!(host.requests.read(&mut [0]).unwrap(), 0);
                assert_eq!(host.arm.read(&mut [0]).unwrap(), 0);
                assert_eq!(
                    host.replies.write(&[1]).unwrap_err().kind(),
                    io::ErrorKind::BrokenPipe
                );
                drop(host);
                // Explicit only after fixture disposes *all* old owners. A real
                // launcher/service additionally proves the RFB worker barrier.
                s.retired_after_barrier(k).unwrap();
                h.retired_after_barrier(k).unwrap();
                last = Some(k.generation);
            }
        }
        assert_eq!(kernel_fds(), count);
    }

    #[test]
    fn wrong_generation_document_nonce_and_header_field_close_and_release_all_received_handles() {
        let count = kernel_fds();
        for i in 0..6 {
            let (mut h, mut s) = setup();
            let (_, child) = fresh().unwrap();
            let k = Key::new(n(91), n(4), [13; 16], PREFIX).unwrap();
            let mut b = encode(ATTACH, k);
            match i {
                0 => b[37] ^= 1,
                1 => b[5] ^= 1,
                2 => b[21..37].fill(0),
                3 => b[13..21].fill(0),
                4 => b[4] = ATTACHED,
                _ => b[1] ^= 1,
            }
            assert!(transmit(h.control.fd().unwrap(), &b, &child_rights(&child)).unwrap());
            drop(child);
            assert!(s.poll_attach().is_err());
            assert!(s.control.socket.is_none());
            assert!(h.idle_check().is_err());
        }
        assert_eq!(kernel_fds(), count);
    }

    #[test]
    fn rejects_wrong_count_truncated_data_truncated_rights_and_mixed_credentials_with_no_leaks() {
        let count = kernel_fds();
        for i in 0..7 {
            let (h, mut s) = setup();
            let (_host, child) = fresh().unwrap();
            let rights = child_rights(&child);
            let key = Key::new(n(91), n(2), [14; 16], PREFIX).unwrap();
            let b = encode(ATTACH, key);
            let fd = h.control.fd().unwrap();
            match i {
                0 => assert!(transmit(fd, &b, &[]).unwrap()),
                1 => assert!(transmit(fd, &b, &rights[..2]).unwrap()),
                2 => assert!(
                    transmit(fd, &b, &[rights[0], rights[1], rights[2], rights[2]]).unwrap()
                ),
                3 => assert!(transmit(fd, &b[..FRAME - 1], &rights).unwrap()),
                4 => assert!(transmit(fd, &[b.as_slice(), &[0; 17]].concat(), &rights).unwrap()),
                5 => unknown_room_send(fd, &b, &[rights[2]; 96]),
                _ => {
                    opt_int(s.control.fd().unwrap(), libc::SO_PASSCRED, 1).unwrap();
                    assert!(transmit(fd, &b, &rights).unwrap());
                }
            }
            assert!(s.poll_attach().is_err(), "bad case {i}");
            assert!(s.control.socket.is_none());
        }
        assert_eq!(kernel_fds(), count);
    }

    #[test]
    fn wrong_roles_aliases_blocking_and_peer_loss_never_adopt() {
        let count = kernel_fds();
        for i in 0..7 {
            let (h, mut s) = setup();
            let (host, child) = fresh().unwrap();
            let rights = child_rights(&child);
            let key = Key::new(n(91), n(1), [7; 16], PREFIX).unwrap();
            let b = encode(ATTACH, key);
            let fd = h.control.fd().unwrap();
            match i {
                0 => assert!(transmit(fd, &b, &[rights[0], rights[2], rights[1]]).unwrap()),
                1 => assert!(
                    transmit(fd, &b, &[rights[0], rights[1], host.requests.as_raw_fd()]).unwrap()
                ), // same pipefs inode
                2 => assert!(transmit(fd, &b, &[rights[0], rights[1], rights[1]]).unwrap()),
                3 => assert!(transmit(fd, &b, &[fd, rights[1], rights[2]]).unwrap()),
                4 => {
                    child.arm.set_nonblocking(false).unwrap();
                    assert!(transmit(fd, &b, &rights).unwrap());
                }
                5 => {
                    drop(host);
                    assert!(transmit(fd, &b, &rights).unwrap());
                }
                _ => {
                    let mut endpoints = [-1; 2];
                    assert_eq!(
                        unsafe {
                            libc::socketpair(
                                libc::AF_UNIX,
                                libc::SOCK_DGRAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                                0,
                                endpoints.as_mut_ptr(),
                            )
                        },
                        0
                    );
                    let [rogue, _opposite] =
                        endpoints.map(|fd| unsafe { OwnedFd::from_raw_fd(fd) });
                    assert!(transmit(fd, &b, &[rogue.as_raw_fd(), rights[1], rights[2]]).unwrap());
                }
            }
            assert!(s.poll_attach().is_err(), "bad role {i}");
        }
        assert_eq!(kernel_fds(), count);
    }

    #[test]
    fn named_fifo_abstract_socket_wrong_control_type_and_missing_cloexec_are_refused() {
        let count = kernel_fds();
        let dir = std::env::var_os("TMPDIR").expect("fixture-local TMPDIR");
        let path = std::path::PathBuf::from(dir).join("rfm-named-fifo.fixture");
        let path_s = CString::new(path.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(path_s.as_ptr(), 0o600) }, 0);
        let fifo = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(&path)
            .unwrap();
        fs::remove_file(&path).unwrap();
        assert!(pipe_role(fifo.as_raw_fd(), libc::O_RDONLY).is_err());
        drop(fifo);
        // SAFETY: only local test socketpair. Linux allows assigning an
        // abstract endpoint name to one already connected socketpair half.
        let (c, s) = UnixStream::pair().unwrap();
        c.set_nonblocking(true).unwrap();
        s.set_nonblocking(true).unwrap();
        let mut addr: libc::sockaddr_un = unsafe { mem::zeroed() };
        addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
        let name = format!("rfm1-test-{}", std::process::id());
        for (slot, b) in addr.sun_path.iter_mut().skip(1).zip(name.bytes()) {
            *slot = b as libc::c_char;
        }
        let sized = (mem::size_of::<libc::sa_family_t>() + 1 + name.len()) as libc::socklen_t;
        let bound = unsafe {
            libc::bind(
                c.as_raw_fd(),
                ptr::addr_of!(addr).cast::<libc::sockaddr>(),
                sized,
            )
        };
        if bound == 0 {
            assert!(socket_role(c.as_raw_fd(), libc::SOCK_STREAM).is_err());
            assert!(socket_role(s.as_raw_fd(), libc::SOCK_STREAM).is_err());
        } else {
            assert!(matches!(
                last().kind(),
                io::ErrorKind::PermissionDenied | io::ErrorKind::InvalidInput
            ));
            eprintln!(
                "Abstract socket bind not available; only the real unnamed/control and named-FIFO negatives were run."
            );
        }
        drop((c, s));
        let (h, t) = UnixStream::pair().unwrap();
        h.set_nonblocking(true).unwrap();
        assert!(HostRotation::from_committed_owned(h.into(), n(1)).is_err());
        drop(t);
        let (h, t) = socketpair().unwrap();
        assert_eq!(unsafe { libc::fcntl(h.as_raw_fd(), libc::F_SETFD, 0) }, 0);
        assert!(HostRotation::from_committed_owned(h, n(1)).is_err());
        drop(t);
        assert_eq!(kernel_fds(), count);
    }

    #[test]
    fn exact_unnamed_control_receipt_cannot_replay_duplicate_attach_or_late_eof() {
        let count = kernel_fds();
        for i in 0..5 {
            let (mut h, mut s) = setup();
            let k = h.prepare(n(1), [12; 16]).unwrap();
            assert!(h.poll_send().unwrap());
            match i {
                0 => {
                    let _ = s.poll_attach().unwrap().unwrap();
                    let mut forged = encode(ATTACHED, k);
                    forged[21] ^= 1;
                    assert!(transmit(s.control.fd().unwrap(), &forged, &[]).unwrap());
                    assert!(h.poll_attached().is_err());
                }
                1 => {
                    let _ = s.poll_attach().unwrap().unwrap();
                    assert!(transmit(s.control.fd().unwrap(), &encode(ATTACHED, k), &[]).unwrap());
                    assert!(transmit(s.control.fd().unwrap(), &encode(ATTACHED, k), &[]).unwrap());
                    assert!(h.poll_attached().is_err());
                }
                2 => {
                    let _ = s.poll_attach().unwrap().unwrap();
                    assert!(
                        transmit(
                            s.control.fd().unwrap(),
                            &encode(ATTACHED, k),
                            &[s.pre_ack.as_ref().unwrap().1.arm.as_raw_fd()]
                        )
                        .unwrap()
                    );
                    assert!(h.poll_attached().is_err());
                }
                3 => {
                    // The queued old control packet's rights are kernel-owned until
                    // the peer is closed, not an anchor giving permission on EOF.
                    s.close();
                    assert!(h.poll_attached().is_err());
                }
                _ => {
                    let child = s.poll_attach().unwrap().unwrap();
                    let old_service = s.poll_ack(child).unwrap().unwrap();
                    let (_, old_host) = h.poll_attached().unwrap().unwrap();
                    drop((old_host, old_service));
                    s.retired_after_barrier(k).unwrap();
                    h.retired_after_barrier(k).unwrap();
                    let (_host, fresh) = fresh().unwrap();
                    assert!(
                        transmit(
                            h.control.fd().unwrap(),
                            &encode(ATTACH, k),
                            &child_rights(&fresh)
                        )
                        .unwrap()
                    );
                    assert!(s.poll_attach().is_err());
                }
            }
        }
        assert_eq!(kernel_fds(), count);
    }

    #[test]
    fn nonblocking_retry_keeps_exact_owned_bundle_until_atomic_real_send() {
        let count = kernel_fds();
        {
            let (mut h, mut s) = setup();
            let hfd = h.control.fd().unwrap();
            let sfd = s.control.fd().unwrap();
            opt_int(hfd, libc::SO_SNDBUF, 4096).unwrap();
            let filler = [0; FRAME];
            let mut queued = 0;
            while transmit(hfd, &filler, &[]).unwrap() {
                queued += 1;
                assert!(queued < 1000, "expected bounded real socket backpressure");
            }
            assert!(queued >= 1);
            let key = h.prepare(n(1), [3; 16]).unwrap();
            assert!(!h.poll_send().unwrap());
            assert!(h.pending.as_ref().unwrap().service.is_some());
            // Test-only drain of the backpressure filler, not a decoder bypass
            // in the real role. The actual attachment still goes through it.
            for _ in 0..queued {
                assert_eq!(receive(sfd, 0).unwrap().unwrap().bytes, filler);
            }
            assert!(h.poll_send().unwrap());
            let adopted = s.poll_attach().unwrap().unwrap();
            assert_eq!(adopted, key);
            let _ends = s.poll_ack(adopted).unwrap().unwrap();
            assert!(h.poll_attached().unwrap().is_some());
        }
        assert_eq!(kernel_fds(), count);
    }

    #[test]
    fn kernel_pidfd_ancillary_is_rejected_and_closed_if_supported() {
        let count = kernel_fds();
        {
            const SO_PASSPIDFD: libc::c_int = 76; // Linux asm-generic/socket.h
            let (h, mut s) = setup();
            if let Err(e) = opt_int(s.control.fd().unwrap(), SO_PASSPIDFD, 1) {
                assert!(matches!(
                    e.raw_os_error(),
                    Some(libc::ENOPROTOOPT | libc::EINVAL)
                ));
                eprintln!("SO_PASSPIDFD unavailable; mixed SCM_CREDENTIALS test still required.");
                return;
            }
            let (_host, child) = fresh().unwrap();
            let key = Key::new(n(91), n(1), [5; 16], PREFIX).unwrap();
            assert!(
                transmit(
                    h.control.fd().unwrap(),
                    &encode(ATTACH, key),
                    &child_rights(&child)
                )
                .unwrap()
            );
            assert!(s.poll_attach().is_err());
        }
        assert_eq!(kernel_fds(), count);
    }
    #[test]
    fn service_holds_unacknowledged_fds_and_closes_on_wrong_ack_or_unsent_abandon() {
        let count = kernel_fds();
        {
            let (mut h, mut s) = setup();
            let abandoned = h.prepare(n(1), [3; 16]).unwrap();
            h.abandon_unsent(abandoned).unwrap();
            assert!(s.poll_attach().unwrap().is_none());
            let k = h.prepare(n(2), [4; 16]).unwrap();
            assert!(h.poll_send().unwrap());
            assert_eq!(s.poll_attach().unwrap(), Some(k));
            let mut wrong = k;
            wrong.nonce[0] ^= 1;
            assert!(s.poll_ack(wrong).is_err());
            assert!(s.pre_ack.is_none());
            assert!(h.poll_attached().is_err());
        }
        assert_eq!(kernel_fds(), count);
    }

    #[test]
    fn last_retired_descriptor_identity_is_not_a_fresh_attachment_under_new_key() {
        let count = kernel_fds();
        {
            let (mut h, mut s) = setup();
            let k = h.prepare(n(1), [12; 16]).unwrap();
            assert!(h.poll_send().unwrap());
            assert_eq!(s.poll_attach().unwrap(), Some(k));
            let old = s.poll_ack(k).unwrap().unwrap();
            let (_, old_host) = h.poll_attached().unwrap().unwrap();
            // Fault injection intentionally retains exactly the old private
            // graph in this fixture despite declaring an external barrier.
            s.retired_after_barrier(k).unwrap();
            h.retired_after_barrier(k).unwrap();
            let forged = Key::new(n(91), n(2), [13; 16], PREFIX).unwrap();
            assert!(
                transmit(
                    h.control.fd().unwrap(),
                    &encode(ATTACH, forged),
                    &child_rights(&old)
                )
                .unwrap()
            );
            assert!(s.poll_attach().is_err());
            drop((old, old_host));
        }
        assert_eq!(kernel_fds(), count);
    }
}
