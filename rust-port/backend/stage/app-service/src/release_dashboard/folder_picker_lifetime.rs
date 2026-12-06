//! Dormant Linux picker ownership only. No request, response parser,
//! listener access, grant or text is exposed to routes from this module.

use super::managed_parent_end::ParentEnd;
use super::browse_bootstrap::{OwnedPeerLease, PeerLease};
use super::folder_picker_adopt::{BROWSE_TAIL, ManagedBrowseFds, ManagedPickerFds, ROTATION_TAIL, TAIL_FLAG};
use std::{ffi::OsString, io, path::Path, sync::Mutex, time::{Duration, Instant}};
use super::{Session, browse_commit_wire::CommitReader, owned_browse_loop::{NativeWriteContext,OwnedBrowse}};
use tokio::sync::oneshot;
use super::rotating_browse::RotatingBrowse;

pub(crate) enum DormantPicker {
    Pipes(ManagedPickerFds),
    Browse {
        prior: Option<ManagedBrowseFds>,
        lease: OwnedPeerLease,
        reader: CommitReader,
        live: Option<OwnedBrowse>,
        rotation: Option<std::os::fd::OwnedFd>,
        rotated: Option<RotatingBrowse>,
    },
}

impl DormantPicker {
    pub(super) fn browse_lease(&self) -> Option<PeerLease> {
        match self {
            Self::Browse {prior: Some(browse), lease, ..} if browse.dormant_peers_open() => Some(lease.observer()),
            _ => None,
        }
    }

    fn keep_open(&mut self, session: &Mutex<Session>, sink:Option<&NativeWriteContext>) -> bool {
        match self {
            Self::Pipes(pipes) => pipes.idle_peer_open(),
            Self::Browse {prior, reader, live,rotation,rotated,..} => {
                let now=Instant::now();
                if let Some(owner)=rotated.as_mut(){
                    let Ok(state)=session.lock() else {return false;};
                    let cookie=state.cookie;
                    drop(state);
                    return owner.tick(cookie,now,sink);
                }
                if rotation.as_ref().is_some_and(|fd| {
                    use std::os::fd::AsRawFd;
                    let mut probe=libc::pollfd {fd:fd.as_raw_fd(),events:libc::POLLIN,revents:0};
                    // SAFETY: timeout zero, valid pollfd and held OwnedFd.
                    unsafe {libc::poll(&mut probe,1,0)!=0}
                }) { return false; }
                if let Some(live)=live.as_mut() {
                    // Never hold the HTTP session lock during chooser I/O.
                    let Ok(state)=session.lock() else {return false;};
                    let cookie=state.cookie;
                    drop(state);
                    return live.tick(cookie, now, sink);
                }
                let Some(browse)=prior.as_mut() else {return false;};
                if !browse.other_peers_open() {
                    return false;
                }
                let Ok(mut session) = session.lock() else { return false; };
                if !reader.tick(&mut browse.binding, now, &mut session) {
                    return false;
                }
                drop(session);
                if let Some(bound)=reader.take_bound() {
                    let initial=prior.take().expect("exact inherited roles");
                    if let Some(socket)=rotation.take(){
                        *rotated=RotatingBrowse::after_commit(bound,initial,socket).ok();
                        return rotated.is_some();
                    }
                    *live=OwnedBrowse::after_commit(bound,initial);
                    return live.is_some();
                }
                true
            }
        }
    }
}

/// Admit the exact existing owned launcher tail before the Tokio macro is
/// invoked. No tail leaves argv untouched; a present invalid, mixed, or
/// non-idle handoff fails before the original startup can open anything.
///
/// # Safety
/// Call once in the fresh single-threaded exec entry point, before any other
/// code can adopt/close descriptors or start a runtime. The transferred raw FDs
/// belong exclusively to the verified adjacent managed parent handoff.
pub(crate) unsafe fn take_managed_tail(
    mut args: Vec<OsString>,
) -> io::Result<(Vec<OsString>, Option<DormantPicker>,Option<super::owned_storage::Peer>,Option<super::managed_analytics::Peer>)> {
    if args.iter().any(|arg| arg == BROWSE_TAIL) {
        // SAFETY: the exact transfer is consumed once before runtime startup.
        // The adopter rejects mixed or arbitrary modes, duplicate descriptors,
        // and a peer other than the known adjacent managed launcher.
        let (mut browse,storage,analytics) = unsafe { ManagedBrowseFds::adopt_managed_argv(&args)? };
        if !browse.dormant_peers_open() {
            return Err(invalid());
        }
        let rotation=browse.rotation.take();
        args.truncate(5);
        return Ok((args, Some(DormantPicker::Browse {
            prior:Some(browse),
            lease:OwnedPeerLease::new(),
            reader:CommitReader::default(),
            live:None,
            rotation,
            rotated:None,
        }),storage,analytics));
    }
    if args.iter().any(|arg| arg == super::owned_storage::FLAG || arg == ROTATION_TAIL || arg == super::managed_analytics::FLAG) {return Err(invalid());}
    if !args.iter().any(|arg| arg == TAIL_FLAG) {
        return Ok((args,None,None,None));
    }
    let [public, root, port, value, managed, flag, _, _] = args.as_slice() else {
        return Err(invalid());
    };
    if public != "--public"
        || !Path::new(root).is_absolute()
        || port != "--port"
        || value != "0"
        || managed != "--managed"
        || flag != TAIL_FLAG
    {
        return Err(invalid());
    }
    // SAFETY: the exact transfer is consumed once in the isolated startup
    // defined above; the adopter also validates roles and restores CLOEXEC.
    let fds = unsafe { ManagedPickerFds::adopt(&args[5..])? };
    if !fds.idle_peer_open() {
        return Err(invalid());
    }
    args.truncate(5);
    Ok((args, Some(DormantPicker::Pipes(fds)),None,None))
}

/// Own the dormant channels only in the already-existing managed shutdown
/// future. Peer loss/input retires this dormant pair but never shuts down
/// ordinary HTTP. Termination of the existing parent monitor alone closes
/// the managed listener; only the observed EOF variant can be clean.
pub(crate) async fn close_before_grace(
    mut parent_end: oneshot::Receiver<ParentEnd>,
    picker: Option<DormantPicker>,
    session: &Mutex<Session>,
    sink:Option<NativeWriteContext>,
) -> ParentEnd {
    if let Some(mut picker) = picker {
        let mut idle = tokio::time::interval(Duration::from_millis(50));
        idle.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                result = &mut parent_end => {
                    drop(picker);
                    return ParentEnd::from_monitor(result.ok());
                }
                _ = idle.tick() => {
                    if !picker.keep_open(session,sink.as_ref()) {
                        drop(picker);
                        break;
                    }
                }
            }
        }
    }
    ParentEnd::from_monitor(parent_end.await.ok())
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "Invalid managed folder-picker descriptor handoff.",
    )
}
