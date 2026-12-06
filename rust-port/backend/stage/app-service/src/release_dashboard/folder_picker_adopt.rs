//! Early Linux child-side adoption of the installed launcher's two private
//! picker pipes. The service uses only its dormant lifetime guard.
//! The handoff is not Dashboard authentication or chooser-result authority.
//! It leaves the managed stdin, readiness stdout, and stderr untouched.

#![cfg(target_os = "linux")]

use super::folder_picker_channel::PickerService;
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Read, Write},
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::ffi::OsStrExt,
    },
};

pub(crate) const TAIL_FLAG: &str = "--private-folder-picker-fds";
const MAX_FD: RawFd = 1_048_575;

pub(crate) struct PickerReplyIn(File);
pub(crate) struct PickerRequestOut(File);

impl Read for PickerReplyIn {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.0.read(bytes)
    }
}

impl Write for PickerRequestOut {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

pub(crate) type ManagedPickerChannel = PickerService<PickerReplyIn, PickerRequestOut>;

pub(crate) struct ManagedPickerFds {
    replies: PickerReplyIn,
    requests: PickerRequestOut,
}

impl ManagedPickerFds {
    pub(super) fn from_attached_roles(replies:File,requests:File)->Self{
        Self{replies:PickerReplyIn(replies),requests:PickerRequestOut(requests)}
    }

    /// Accept only the full private tail, request writer first and reply
    /// reader second. The caller must already have validated the explicit
    /// managed launch mode and stop startup on any error. No ambient fallback.
    ///
    /// # Safety
    /// Run once as the fresh, single-threaded Linux child of the reviewed
    /// launcher, before starting runtimes, workers or descendants. No code or
    /// signal handler may concurrently close, replace, or adopt the passed
    /// FDs. Successful validation transfers ownership of these open FDs;
    /// neither may already be owned by another Rust object in this process.
    pub(crate) unsafe fn adopt(tail: &[OsString]) -> io::Result<Self> {
        let [flag, requests, replies] = tail else {
            return Err(invalid());
        };
        if flag != TAIL_FLAG {
            return Err(invalid());
        }
        let requests = descriptor(requests)?;
        let replies = descriptor(replies)?;
        if requests == replies
            || anonymous_endpoint(requests, libc::O_WRONLY)?
                == anonymous_endpoint(replies, libc::O_RDONLY)?
        {
            return Err(invalid());
        }

        // SAFETY: both endpoints are distinct, open, validated, and now
        // transferred exactly once under the exclusive-child contract above.
        let (requests, replies) = unsafe {
            (
                OwnedFd::from_raw_fd(requests),
                OwnedFd::from_raw_fd(replies),
            )
        };
        restore_cloexec(&requests)?;
        restore_cloexec(&replies)?;
        Ok(Self {
            requests: PickerRequestOut(File::from(requests)),
            replies: PickerReplyIn(File::from(replies)),
        })
    }

    /// A dormant pair never reads or writes a frame. A readable reply is
    /// unsolicited, and peer close or poll failure retires both ends.
    pub(crate) fn idle_peer_open(&self) -> bool {
        let mut endpoints = [
            libc::pollfd {
                fd: self.replies.0.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: self.requests.0.as_raw_fd(),
                events: 0, // Still report POLLERR/POLLHUP, not writability.
                revents: 0,
            },
        ];
        // SAFETY: exact initialized pollfd storage; both FDs are retained.
        // Timeout 0 is nonblocking; no path, input read, or output action.
        (unsafe { libc::poll(endpoints.as_mut_ptr(), endpoints.len() as libc::nfds_t, 0) }) == 0
    }

    pub(super) fn into_io(self) -> (PickerReplyIn, PickerRequestOut) {
        (self.replies, self.requests)
    }

    /// Consume the exact directions into the existing bounded protocol. The
    /// caller provides the fresh service-local listener generation, not argv
    /// or an HTTP value. This does not arm a picker route or create a grant.
    pub(crate) fn into_channel(self, generation: [u8; 16]) -> ManagedPickerChannel {
        PickerService::new(self.replies, self.requests, generation)
    }
}

fn descriptor(value: &OsStr) -> io::Result<RawFd> {
    let bytes = value.as_bytes();
    if bytes.len() > 7 {
        return Err(invalid());
    }
    decimal(bytes)
        .and_then(|n| RawFd::try_from(n).ok())
        .filter(|fd| (3..=MAX_FD).contains(fd))
        .ok_or_else(invalid)
}

fn anonymous_endpoint(fd: RawFd, role: libc::c_int) -> io::Result<u64> {
    // Read the kernel's spelling for this descriptor, not the target. A
    // named FIFO, socket, character device or regular file is not a pipefs
    // descriptor. Unavailable or unrecognized own procfs fails closed.
    let target = fs::read_link(format!("/proc/self/fd/{fd}")).map_err(|_| invalid())?;
    let expected_inode = target
        .as_os_str()
        .as_bytes()
        .strip_prefix(b"pipe:[")
        .and_then(|bytes| bytes.strip_suffix(b"]"))
        .and_then(decimal)
        .ok_or_else(invalid)?;

    // SAFETY: GETFD and GETFL take no variable argument or pointer. fstat
    // writes one matching libc::stat and its output is read only on success.
    // The caller's exclusive startup contract makes these checks refer to
    // the same transferred descriptor as the procfs identity above.
    let mut stat = MaybeUninit::<libc::stat>::uninit();
    let (descriptor_flags, status_flags, result) = unsafe {
        (
            libc::fcntl(fd, libc::F_GETFD),
            libc::fcntl(fd, libc::F_GETFL),
            libc::fstat(fd, stat.as_mut_ptr()),
        )
    };
    if descriptor_flags != 0
        || status_flags < 0
        || status_flags & libc::O_ACCMODE != role
        || status_flags & libc::O_NONBLOCK == 0
        || status_flags & (libc::O_PATH | libc::O_DIRECT | libc::O_ASYNC) != 0
        || result != 0
    {
        return Err(invalid());
    }
    // SAFETY: successful fstat initialized this exact ABI output buffer.
    let stat = unsafe { stat.assume_init() };
    if stat.st_mode & libc::S_IFMT != libc::S_IFIFO
        || u128::from(stat.st_ino) != u128::from(expected_inode)
    {
        return Err(invalid());
    }
    Ok(expected_inode)
}

fn restore_cloexec(fd: &OwnedFd) -> io::Result<()> {
    // SAFETY: this fcntl command takes one integer; fd is retained and live.
    if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } == 0 {
        Ok(())
    } else {
        // Both exclusively adopted fds close if either restore fails.
        Err(invalid())
    }
}

fn decimal(bytes: &[u8]) -> Option<u64> {
    if bytes.is_empty() || bytes.len() > 20 || bytes[0] == b'0' {
        return None;
    }
    bytes.iter().try_fold(0_u64, |value, byte| {
        if !byte.is_ascii_digit() {
            return None;
        }
        value.checked_mul(10)?.checked_add(u64::from(byte - b'0'))
    })
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "Invalid managed folder-picker descriptor handoff.",
    )
}

pub(crate) const ROTATION_TAIL: &str = "--private-folder-modal-rotation-fd";

pub(crate) const BROWSE_TAIL: &str = "--private-folder-browse-fds";

pub(crate) struct ManagedBrowseFds {
    pub(crate) binding: std::os::unix::net::UnixStream,
    pub(crate) arm: std::os::unix::net::UnixStream,
    pub(crate) picker: ManagedPickerFds,
    pub(super) rotation: Option<OwnedFd>,
}

impl ManagedBrowseFds {
    /// Transport only. This does not authenticate a Dashboard, bind a document,
    /// match a gesture, or authorize file access. Caller must stop startup on
    /// any failure.
    ///
    /// # Safety
    /// Once, in the fresh managed child, before runtime/thread creation. All
    /// transferred descriptors must be unowned by Rust and not subject to
    /// concurrent replacement, close, or adoption.
    pub(crate) unsafe fn adopt_managed_argv(argv: &[OsString]) -> io::Result<(Self,Option<super::owned_storage::Peer>,Option<super::managed_analytics::Peer>)> {
        use std::path::Path;
        let (exact, storage, rotation, analytics) = match argv {
            [prior @ .., storage_flag, storage, rotation_flag, rotation, analytics_flag, analytics]
                if prior.len()==10 && storage_flag==super::owned_storage::FLAG
                    && rotation_flag==ROTATION_TAIL && analytics_flag==super::managed_analytics::FLAG =>
                (prior,Some(storage.as_os_str()),Some(rotation.as_os_str()),Some(analytics.as_os_str())),
            [prior @ .., storage_flag, storage, rotation_flag, rotation]
                if prior.len()==10 && storage_flag==super::owned_storage::FLAG
                    && rotation_flag==ROTATION_TAIL =>
                (prior,Some(storage.as_os_str()),Some(rotation.as_os_str()),None),
            [prior @ .., storage_flag, storage] if prior.len()==10 && storage_flag==super::owned_storage::FLAG =>
                (prior,Some(storage.as_os_str()),None,None),
            prior if prior.len()==10 => (prior,None,None,None),
            _ => return Err(invalid()),
        };
        let [public_flag, public, port_flag, port, managed, flag, binding, arm, request, reply] = exact
        else { return Err(invalid()); };
        if public_flag != "--public"
            || port_flag != "--port"
            || port != "0"
            || managed != "--managed"
            || flag != BROWSE_TAIL
        {
            return Err(invalid());
        }

        // SAFETY: infallible kernel getters without memory arguments.
        let (parent, euid, egid) = unsafe { (libc::getppid(), libc::geteuid(), libc::getegid()) };
        let me = fs::read_link("/proc/self/exe").map_err(|_| invalid())?;
        let parent_link = format!("/proc/{parent}/exe");
        let launcher = fs::read_link(&parent_link).map_err(|_| invalid())?;
        let bin = me.parent().ok_or_else(invalid)?;
        let expected_public = bin
            .parent()
            .ok_or_else(invalid)?
            .join("share/rel-ai-mcp/public");
        if parent <= 1
            || me.file_name() != Some(OsStr::new("relai-service"))
            || launcher != bin.join("rel-ai-mcp")
            || Path::new(public) != expected_public
            || std::env::current_dir().map_err(|_| invalid())? != expected_public
        {
            return Err(invalid());
        }

        // Re-open no application data; only compare each proc executable's
        // inode with the same no-symlink adjacent entry, detecting replacement.
        let same_executable=|proc:&Path, installed:&Path| -> io::Result<bool>{
            use std::os::unix::fs::MetadataExt;
            let exe=fs::metadata(proc)?;
            let entry=fs::symlink_metadata(installed)?;
            Ok(entry.is_file() && (exe.dev(),exe.ino())==(entry.dev(),entry.ino()))
        };
        if !same_executable(Path::new("/proc/self/exe"),&me)?
            || !same_executable(Path::new(&parent_link),&launcher)?
        {return Err(invalid());}

        let [binding, arm, request, reply] =
            [binding, arm, request, reply].map(|value| descriptor(value));
        let (binding, arm, request, reply) = (binding?, arm?, request?, reply?);
        let storage=storage.map(descriptor).transpose()?;
        let mut fds=vec![binding,arm,request,reply];
        fds.extend(storage);
        let rotation=rotation.map(descriptor).transpose()?;
        fds.extend(rotation);
        let analytics=analytics.map(descriptor).transpose()?;
        fds.extend(analytics);
        distinct_private_roles(&fds, parent, euid, egid)?;
        for fd in [storage,rotation,analytics].into_iter().flatten() {
            let mut probe=libc::pollfd{fd,events:libc::POLLIN,revents:0};
            if unsafe {libc::poll(&mut probe,1,0)}!=0 {return Err(invalid());}
        }

        // No admission if original parent disappeared or changed by exec.
        // SAFETY: getppid does not touch memory; repeated proc check fails closed.
        if unsafe { libc::getppid() } != parent
            || fs::read_link(parent_link).map_err(|_| invalid())? != launcher
        {
            return Err(invalid());
        }
        // All descriptors -- including storage -- were checked for
        // number and same-object aliases BEFORE constructing any owner.
        // SAFETY: this is a fresh exec with exclusive fd ownership.
        let (binding,arm,storage,rotation,analytics)=unsafe {
            (OwnedFd::from_raw_fd(binding),OwnedFd::from_raw_fd(arm),
             storage.map(|fd| OwnedFd::from_raw_fd(fd)),
             rotation.map(|fd| OwnedFd::from_raw_fd(fd)),
             analytics.map(|fd| OwnedFd::from_raw_fd(fd)))
        };
        restore_cloexec(&binding)?;
        restore_cloexec(&arm)?;
        for fd in [&storage,&rotation,&analytics].into_iter().flatten() {restore_cloexec(fd)?;}
        // SAFETY: repeats the already validated private pipe roles; neither
        // can alias any of the already owned streams.
        let picker=unsafe {ManagedPickerFds::adopt(&[TAIL_FLAG.into(),request.to_string().into(),reply.to_string().into()])}?;
        Ok((Self {
            binding:binding.into(),
            arm:arm.into(),
            picker,
            rotation,
        },storage.map(|fd|super::owned_storage::Peer::from_validated(fd.into())),
          analytics.map(|fd|super::managed_analytics::Peer::from_validated(fd.into()))))
    }

    // The arm and picker channels still have no active protocol until the
    // later view/gesture boundary. Only the binding channel has a prelude.
    pub(super) fn other_peers_open(&self) -> bool {
        super::browse_commit_wire::stream_idle(&self.arm) && self.picker.idle_peer_open()
    }

    // Before any live Dashboard scope, there must be no bytes. All transports
    // share a lifetime: loss of any endpoint means drop the whole envelope.
    pub(crate) fn dormant_peers_open(&self) -> bool {
        let mut controls = [
            libc::pollfd {
                fd: self.binding.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: self.arm.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        // SAFETY: both structs are initialized and descriptors are retained.
        (unsafe { libc::poll(controls.as_mut_ptr(), controls.len() as libc::nfds_t, 0) }) == 0
            && self.picker.idle_peer_open()
    }
}

fn distinct_private_roles(fds:&[RawFd], parent:libc::pid_t,uid:libc::uid_t,gid:libc::gid_t)->io::Result<()> {
    if !matches!(fds.len(),4..=7) || (0..fds.len()).any(|i|fds[..i].contains(&fds[i])) {return Err(invalid());}
    // Do not let an additional number reopen the ready/stdin lifetime ends.
    // These existing roles stay supervised independently.
    let mut identities=Vec::with_capacity(fds.len()+3);
    for fd in 0..3 {
        if let Ok(id)=fd_identity(fd) { identities.push(id); }
    }
    for (i,&fd) in fds.iter().enumerate(){
        match i {
            0|1|4|5|6 => {
                let kind = if i==5 {libc::SOCK_SEQPACKET} else {libc::SOCK_STREAM};
                control_endpoint(fd,parent,uid,gid,kind)?;
                if !unnamed(fd,libc::getsockname)||!unnamed(fd,libc::getpeername){return Err(invalid());}
            }
            2 => { anonymous_endpoint(fd,libc::O_WRONLY)?; }
            3 => { anonymous_endpoint(fd,libc::O_RDONLY)?; }
            _=> return Err(invalid())
        }
        let identity=fd_identity(fd)?;
        if identities.contains(&identity) {return Err(invalid());}
        identities.push(identity);
    }
    Ok(())
}
fn fd_identity(fd:RawFd)->io::Result<(libc::dev_t,libc::ino_t)> {
    let mut st=MaybeUninit::<libc::stat>::uninit();
    if unsafe{libc::fstat(fd,st.as_mut_ptr())} !=0 {return Err(invalid());}
    // SAFETY: fstat succeeded on a still stable fd.
    let st=unsafe{st.assume_init()};
    Ok((st.st_dev,st.st_ino))
}
type SocketName=unsafe extern "C" fn(RawFd,*mut libc::sockaddr,*mut libc::socklen_t)->libc::c_int;
fn unnamed(fd:RawFd,call:SocketName)->bool {
    let mut addr=MaybeUninit::<libc::sockaddr_un>::zeroed();
    let mut len=std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t;
    if unsafe {call(fd,addr.as_mut_ptr().cast(),&mut len)}!=0
        || len as usize!=std::mem::offset_of!(libc::sockaddr_un,sun_path){return false;}
    // SAFETY: zeroed buffer and successful bounded syscall; family initialized.
    unsafe{addr.assume_init().sun_family==libc::AF_UNIX as libc::sa_family_t}
}

fn control_endpoint(
    fd: RawFd,
    parent: libc::pid_t,
    uid: libc::uid_t,
    gid: libc::gid_t,
    kind: libc::c_int,
) -> io::Result<u64> {
    let target = fs::read_link(format!("/proc/self/fd/{fd}")).map_err(|_| invalid())?;
    let inode = target
        .as_os_str()
        .as_bytes()
        .strip_prefix(b"socket:[")
        .and_then(|rest| rest.strip_suffix(b"]"))
        .and_then(decimal)
        .ok_or_else(invalid)?;
    let mut stat = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: standard fixed-signature fcntl commands and initialized ABI output
    // buffer; descriptors are stable during single-threaded startup.
    let (fd_flags, flags, stat_result) = unsafe {
        (
            libc::fcntl(fd, libc::F_GETFD),
            libc::fcntl(fd, libc::F_GETFL),
            libc::fstat(fd, stat.as_mut_ptr()),
        )
    };
    if fd_flags != 0
        || flags < 0
        || flags & libc::O_ACCMODE != libc::O_RDWR
        || flags & libc::O_NONBLOCK == 0
        || flags & (libc::O_PATH | libc::O_ASYNC) != 0
        || stat_result != 0
    {
        return Err(invalid());
    }
    // SAFETY: successful fstat filled the output.
    let stat = unsafe { stat.assume_init() };
    if stat.st_mode & libc::S_IFMT != libc::S_IFSOCK || u128::from(stat.st_ino) != u128::from(inode)
    {
        return Err(invalid());
    }
    let (domain, ty, accepting) = (
        socket_option::<libc::c_int>(fd, libc::SO_DOMAIN)?,
        socket_option::<libc::c_int>(fd, libc::SO_TYPE)?,
        socket_option::<libc::c_int>(fd, libc::SO_ACCEPTCONN)?,
    );
    if (domain, ty, accepting) != (libc::AF_UNIX, kind, 0) {
        return Err(invalid());
    }
    let peer = socket_option::<libc::ucred>(fd, libc::SO_PEERCRED)?;
    if (peer.pid, peer.uid, peer.gid) != (parent, uid, gid) {
        return Err(invalid());
    }
    Ok(inode)
}

// Private callers pass only the Linux fixed integer/ucred ABI for documented
// socket options. No arbitrary option or T is selected by user-visible input.
fn socket_option<T: Copy>(fd: RawFd, option: libc::c_int) -> io::Result<T> {
    let mut result = MaybeUninit::<T>::uninit();
    let size = std::mem::size_of::<T>() as libc::socklen_t;
    let mut len = size;
    // SAFETY: option matches T at every caller and len is writable initialized.
    if unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            option,
            result.as_mut_ptr().cast(),
            &mut len,
        )
    } != 0
        || len != size
    {
        return Err(invalid());
    }
    // SAFETY: Linux filled the entire matching fixed-size ABI value.
    Ok(unsafe { result.assume_init() })
}
