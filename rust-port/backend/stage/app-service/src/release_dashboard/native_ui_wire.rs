//! Private native Browse command/answer framing. Only a launcher-bound
//! unnamed Unix socket supplies this protocol, never HTTP or WebKit JSON.
//! All inputs to the service are closed, path-free actions.
use super::arm::Key;
use super::folder_approval::VerifiedDashboardSession;
use super::native_browse_dispatch::{Answer, Gesture, NativeBrowse, NativeCreate, View};
use super::workspace_write::NativeCreateResult;
use std::{
    io::{self, Read, Write},
    num::NonZeroU64,
    os::unix::net::UnixStream,
    time::Instant,
};

const HEADER: usize = 31;
const LIMIT: usize = 4096;
const BROWSE: u8 = 1;
const RETIRE: u8 = 2;
const SELECTED: u8 = 3;
const CANCELLED: u8 = 4;
const UNAVAILABLE: u8 = 5;
const BOUND: u8 = 6;
const REGISTER: u8 = 7;
const SAVE: u8 = 8;
const SAVED: u8 = 9;
const RETIRED: u8 = 10;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Command {
    Browse(Gesture),
    Retire(View),
}
#[derive(Debug, Eq, PartialEq)]
pub(super) enum Reply {
    Bound(Gesture, Key),
    Selected(Gesture, String),
    Cancelled(Gesture),
    Unavailable(Gesture),
}

struct Body {
    bytes: Vec<u8>,
    cursor: usize,
}
struct Packet {
    tag: u8,
    view: View,
    sequence: Option<NonZeroU64>,
    data: Vec<u8>,
}

struct Buffer {
    socket: Option<UnixStream>,
    input: [u8; HEADER + LIMIT],
    used: usize,
    pending: Option<Body>,
}
impl Buffer {
    fn new(socket: UnixStream) -> io::Result<Self> {
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket: Some(socket),
            input: [0; HEADER + LIMIT],
            used: 0,
            pending: None,
        })
    }
    fn closed() -> io::Error {
        io::ErrorKind::BrokenPipe.into()
    }
    fn invalid() -> io::Error {
        io::ErrorKind::InvalidData.into()
    }
    fn close(&mut self) {
        self.socket = None;
        self.input.fill(0);
        self.used = 0;
        self.pending = None;
    }
    fn read(&mut self, commands: bool) -> io::Result<Option<Packet>> {
        let result = self.read_inner(commands);
        if result.is_err() {
            self.close();
        }
        result
    }
    fn read_inner(&mut self, commands: bool) -> io::Result<Option<Packet>> {
        loop {
            let end = if self.used < HEADER {
                HEADER
            } else {
                let op = self.input[4];
                let data =
                    u16::from_le_bytes(self.input[29..31].try_into().expect("wire length field"))
                        as usize;
                if &self.input[..4] != b"RFB1"
                    || data > LIMIT
                    || (commands && match op {
                        BROWSE | RETIRE | REGISTER => data != 0,
                        SAVE => !(1..=80).contains(&data),
                        _ => true,
                    })
                    || (!commands
                        && match op {
                            BOUND => data != 24,
                            SELECTED => data == 0,
                            CANCELLED | UNAVAILABLE => data != 0,
                            _ => true,
                        })
                {
                    return Err(Self::invalid());
                }
                HEADER + data
            };
            if self.used == end && self.used >= HEADER {
                let view = View {
                    document: read_id(&self.input[5..13]).ok_or_else(Self::invalid)?,
                    modal: read_id(&self.input[13..21]).ok_or_else(Self::invalid)?,
                };
                let sequence = read_id(&self.input[21..29]);
                let tag = self.input[4];
                if matches!(tag, RETIRE | REGISTER) != sequence.is_none() {
                    return Err(Self::invalid());
                }
                let data = self.input[HEADER..end].to_vec();
                self.input[..end].fill(0);
                self.used = 0;
                return Ok(Some(Packet {
                    tag,
                    view,
                    sequence,
                    data,
                }));
            }
            let socket = self.socket.as_mut().ok_or_else(Self::closed)?;
            match socket.read(&mut self.input[self.used..end]) {
                Ok(0) if self.used > 0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(0) => return Err(Self::closed()),
                Ok(n) => self.used += n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                Err(e) => return Err(e),
            }
        }
    }
    fn queue(
        &mut self,
        tag: u8,
        view: View,
        sequence: Option<NonZeroU64>,
        data: &[u8],
    ) -> io::Result<()> {
        if self.socket.is_none() {
            return Err(Self::closed());
        }
        if self.pending.is_some() || data.len() > LIMIT {
            return Err(Self::invalid());
        }
        let mut bytes = Vec::with_capacity(HEADER + data.len());
        bytes.extend_from_slice(b"RFB1");
        bytes.push(tag);
        bytes.extend_from_slice(&view.document.get().to_le_bytes());
        bytes.extend_from_slice(&view.modal.get().to_le_bytes());
        bytes.extend_from_slice(&sequence.map_or(0, NonZeroU64::get).to_le_bytes());
        bytes.extend_from_slice(&(data.len() as u16).to_le_bytes());
        bytes.extend_from_slice(data);
        self.pending = Some(Body { bytes, cursor: 0 });
        Ok(())
    }
    fn flush(&mut self) -> io::Result<bool> {
        let result = self.flush_inner();
        if result.is_err() {
            self.close();
        }
        result
    }
    fn flush_inner(&mut self) -> io::Result<bool> {
        let socket = self.socket.as_mut().ok_or_else(Self::closed)?;
        let Some(body) = self.pending.as_mut() else {
            return Ok(true);
        };
        while body.cursor < body.bytes.len() {
            match socket.write(&body.bytes[body.cursor..]) {
                Ok(0) => return Err(Self::closed()),
                Ok(n) => body.cursor += n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(false),
                Err(e) => return Err(e),
            }
        }
        self.pending = None;
        Ok(true)
    }
}
fn read_id(bytes: &[u8]) -> Option<NonZeroU64> {
    NonZeroU64::new(u64::from_le_bytes(bytes.try_into().expect("wire id field")))
}
fn exact_path(p: &str) -> bool {
    let Some(tail) = p.strip_prefix('/') else {
        return false;
    };
    let trim = p.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    !tail.is_empty()
        && p == trim
        && !p.chars().any(char::is_control)
        && !p.contains('\\')
        && tail.split('/').all(|x| !matches!(x, "" | "." | ".."))
}

pub(super) struct HostLink {
    socket: Buffer,
    pending: Option<Gesture>,
    received_bound: Option<Key>,
}
impl HostLink {
    pub(super) fn new(socket: UnixStream) -> io::Result<Self> {
        Ok(Self {
            socket: Buffer::new(socket)?,
            pending: None,
            received_bound: None,
        })
    }
    pub(super) fn browse(&mut self, request: Gesture) -> io::Result<()> {
        if self.pending.is_some() {
            return Err(Buffer::invalid());
        }
        self.socket
            .queue(BROWSE, request.view, Some(request.sequence), &[])?;
        self.pending = Some(request);
        self.received_bound = None;
        Ok(())
    }
    pub(super) fn retire_view(&mut self, view: View) -> io::Result<()> {
        self.socket.queue(RETIRE, view, None, &[])
    }
    pub(super) fn poll_reply(&mut self) -> io::Result<Option<Reply>> {
        if !self.socket.flush()? {
            return Ok(None);
        }
        let Some(p) = self.socket.read(false)? else {
            return Ok(None);
        };
        let observed = Gesture {
            view: p.view,
            sequence: p.sequence.expect("validated reply"),
        };
        if Some(observed) != self.pending {
            self.socket.close();
            return Err(Buffer::invalid());
        }
        if p.tag == BOUND {
            let key = Key {
                generation: p.data[..16].try_into().expect("verified binding width"),
                serial: u64::from_le_bytes(
                    p.data[16..].try_into().expect("verified binding width"),
                ),
            };
            if self.received_bound.is_some() || key.generation == [0; 16] || key.serial == 0 {
                self.socket.close();
                return Err(Buffer::invalid());
            }
            // Host-only ticket. This is never a renderer-returned field.
            self.received_bound = Some(key);
            return Ok(Some(Reply::Bound(observed, key)));
        }
        if (p.tag == UNAVAILABLE) == self.received_bound.is_some() {
            self.socket.close();
            return Err(Buffer::invalid());
        }
        self.pending = None;
        self.received_bound = None;
        match p.tag {
            CANCELLED => Ok(Some(Reply::Cancelled(observed))),
            UNAVAILABLE => Ok(Some(Reply::Unavailable(observed))),
            SELECTED => {
                if let Ok(path) = String::from_utf8(p.data)
                    && exact_path(&path)
                {
                    Ok(Some(Reply::Selected(observed, path)))
                } else {
                    self.socket.close();
                    Err(Buffer::invalid())
                }
            }
            _ => unreachable!("decoder checked direction"),
        }
    }
}

pub(super) enum SaveAction {
    Write(Gesture, NativeCreate),
    Rejected(Gesture),
}

#[allow(dead_code)]
pub(super) enum RotatingAction {
    Save(SaveAction),
    Retiring(View),
}

pub(super) struct ServiceLink {
    last_rotation_sequence: u64,
    rotation_registered: Option<View>,
    rotation_retiring: Option<View>,
    rotation_retired: Option<View>,
    socket: Buffer,
    pending: Option<Gesture>,
}
impl ServiceLink {
    pub(super) fn new(socket: UnixStream) -> io::Result<Self> {
        Ok(Self {
            socket: Buffer::new(socket)?,
            pending: None,
            last_rotation_sequence: 0,
            rotation_registered: None,
            rotation_retiring: None,
            rotation_retired: None,
        })
    }
    // Call only after the managed RFS1 receipt. No implicit registration
    // via first Browse. The caller never invokes this again after success.
    pub(super) fn register_once(&mut self) -> io::Result<Option<View>> {
        if self.rotation_retiring.is_some() || self.rotation_retired.is_some() || self.rotation_registered.is_some() {
            self.socket.close();
            return Err(Buffer::invalid());
        }
        match self.socket.read(true)? {
            None => Ok(None),
            Some(Packet {tag:REGISTER,view,..}) => Ok(Some(view)),
            _ => Err(Buffer::invalid()),
        }
    }
    pub(super) fn rotation_binding_quiet(&self)->bool{
        self.pending.is_none() && self.socket.pending.is_none() && self.socket.used==0
            && self.socket.socket.as_ref().is_some_and(super::browse_commit_wire::stream_idle)
    }
    pub(super) fn registration_partial(&self) -> bool {
        self.socket.used != 0
    }
    /// The actual managed service should call this from its owner event loop
    /// with the live native-authenticated Dashboard anchor. There is no HTTP
    /// action registration or way to choose a directory through this socket.
    pub(super) fn tick<R: Read, W: Write>(
        &mut self,
        dispatch: &mut NativeBrowse<R, W>,
        current: Option<VerifiedDashboardSession>,
        now: Instant,
    ) -> io::Result<()> {
        self.tick_owned(dispatch,current,now,None).map(|_|())
    }
    pub(super) fn tick_owned<R: Read,W:Write>(
        &mut self,
        dispatch: &mut NativeBrowse<R,W>,
        current: Option<VerifiedDashboardSession>,
        now: Instant,
        save_cwd: Option<&std::path::Path>,
    ) -> io::Result<Option<SaveAction>> {
        let result = if self.rotation_retiring.is_some() {
            Err(Buffer::invalid())
        } else {
            self.tick_inner(dispatch, current, now, save_cwd, None).and_then(|action|match action{
                Some(RotatingAction::Save(action))=>Ok(Some(action)),
                None=>Ok(None),
                Some(RotatingAction::Retiring(_))=>Err(Buffer::invalid()),
            })
        };
        if result.is_err() {
            self.socket.close();
            self.pending = None;
            dispatch.retire();
        }
        result
    }
    /// Optional rotating dispatch. When it observes exact Retire, drop the
    /// old picker, proofs, selected directory pins, and response queue here,
    /// before handing the state to the independent worker-settlement fence.
    #[allow(dead_code)]
    pub(super) fn tick_rotating<R:Read,W:Write>(
        &mut self,slot:&mut Option<NativeBrowse<R,W>>,old:View,
        current:Option<VerifiedDashboardSession>,now:Instant,save_cwd:Option<&std::path::Path>,
    )->io::Result<Option<RotatingAction>>{
        let result=(|| {
            if self.rotation_retiring.is_some()
                || self.rotation_registered.is_some_and(|v|v!=old)
                || self.rotation_retired.is_some() && self.rotation_registered.is_none()
            {return Err(Buffer::invalid());}
            self.tick_inner(slot.as_mut().ok_or_else(Buffer::invalid)?,current,now,save_cwd,Some(old))
        })();
        if result.is_err() || matches!(result,Ok(Some(RotatingAction::Retiring(_)))) {
            if let Some(mut dispatch)=slot.take(){dispatch.retire();}
        }
        if result.is_err(){self.socket.close();self.pending=None;}
        result
    }

    fn tick_inner<R: Read, W: Write>(
        &mut self,
        dispatch: &mut NativeBrowse<R, W>,
        current: Option<VerifiedDashboardSession>,
        now: Instant,
        save_cwd: Option<&std::path::Path>,
        rotating:Option<View>,
    ) -> io::Result<Option<RotatingAction>> {
        if self.socket.pending.is_some() {
            // Never retain a possibly path-bearing reply across owner ticks.
            return Err(Buffer::invalid());
        }
        if let Some(p) = self.socket.read(true)? {
            if let Some(old)=rotating {
                if p.view!=old || current.is_none(){return Err(Buffer::invalid());}
                if p.tag==RETIRE {
                    self.pending=None;
                    self.rotation_retiring=Some(old);
                    return Ok(Some(RotatingAction::Retiring(old)));
                }
                if let Some(sequence)=p.sequence {
                    if sequence.get()<=self.last_rotation_sequence{return Err(Buffer::invalid());}
                    self.last_rotation_sequence=sequence.get();
                }
            }
            if p.tag == SAVE {
                let cwd=save_cwd.ok_or_else(Buffer::invalid)?;
                let current=current.ok_or_else(Buffer::invalid)?;
                if self.pending.is_some() || !self.save_peer_alive()? {
                    return Err(Buffer::invalid());
                }
                let g=Gesture { view:p.view, sequence:p.sequence.expect("checked Save") };
                let alias=std::str::from_utf8(&p.data).map_err(|_|Buffer::invalid())?;
                let action=match dispatch.take_save_alias(g,current,alias,cwd,now) {
                    Ok(typed)=> SaveAction::Write(g,typed),
                    Err(_)=> SaveAction::Rejected(g),
                };
                // The actor may keep the reply stream only until one result
                // or scope loss. Close all picker proof channels either way.
                dispatch.retire();
                return Ok(Some(RotatingAction::Save(action)));
            }
            let action = match p.tag {
                BROWSE => Command::Browse(Gesture {
                    view: p.view,
                    sequence: p.sequence.expect("validated begin"),
                }),
                RETIRE => Command::Retire(p.view),
                _ => return Err(Buffer::invalid()), // no second Register
            };
            match action {
                Command::Browse(gesture) => {
                    if self.pending.is_some() {
                        return Err(Buffer::invalid());
                    }
                    if dispatch.begin_browse(gesture, current, now) {
                        self.pending = Some(gesture);
                        let (bound, key) = dispatch.pending_arm().ok_or_else(Buffer::invalid)?;
                        if bound != gesture {
                            return Err(Buffer::invalid());
                        }
                        let mut data = [0; 24];
                        data[..16].copy_from_slice(&key.generation);
                        data[16..].copy_from_slice(&key.serial.to_le_bytes());
                        // Independently correlate to the host's request before
                        // starting the RFA1 arm offer over a different pipe.
                        self.socket
                            .queue(BOUND, gesture.view, Some(gesture.sequence), &data)?;
                        if !self.socket.flush()? {
                            return Err(io::ErrorKind::WouldBlock.into());
                        }
                    } else {
                        self.socket.queue(
                            UNAVAILABLE,
                            gesture.view,
                            Some(gesture.sequence),
                            &[],
                        )?;
                    }
                }
                Command::Retire(view) => {
                    if let Some(c) = dispatch.retire_view(view) {
                        self.answer(c)?;
                    }
                }
            }
        }
        if let Some(answer) = dispatch.poll(current, now) {
            self.answer(answer)?;
        }
        if !self.socket.flush()? {
            // A partial terminal frame cannot escape as a later valid
            // response after GTK or the modal retires. Fail closed and let
            // the host settle on EOF rather than keeping the path in flight.
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(None)
    }
    /// This bypasses the one-shot reply decoder only for the optional new
    /// owner mode. The exact currently active view is an owned value, never
    /// selected from incoming bytes. When true, the caller must drop all
    /// former chooser/pipe pins and revoke or settle the old writer.
    #[allow(dead_code)]
    pub(super) fn poll_exact_rotation_retire(&mut self,old:View)->io::Result<bool>{
        let result=(|| {
            if self.rotation_retiring.is_some() || self.socket.pending.is_some()
                || self.rotation_retired.is_some_and(|retired|retired.document!=old.document || retired.modal>=old.modal)
                || self.rotation_registered.is_some_and(|registered|registered!=old)
            {return Err(Buffer::invalid());}
            match self.socket.read(true)? {
                None=>Ok(false),
                Some(Packet {tag:RETIRE,view,..}) if view==old=>{
                    self.pending=None;
                    self.rotation_retiring=Some(old);
                    Ok(true)
                },
                _=>Err(Buffer::invalid()),
            }
        })();
        if result.is_err() { self.socket.close(); }
        result
    }

    /// The callback may return true only from the modal owner's drain
    /// receipt: no retained chooser/FD/pin, no worker or pending terminal
    /// reply and the writer permit released. No timer or EOF substitutes for
    /// this receipt. This stage only tests framing, not the external receipt.
    #[allow(dead_code)]
    pub(super) fn poll_rotation_ack_after_drain(
        &mut self,old:View,drained:impl FnOnce()->bool,
    )->io::Result<bool>{
        let result=(|| {
            if self.rotation_retiring!=Some(old) || self.socket.pending.is_some() {
                return Err(Buffer::invalid());
            }
            // No Register, Save, or partial frame is admissible while
            // retirement still owns the old slot.
            if self.socket.read(true)?.is_some() || self.socket.used!=0 {
                return Err(Buffer::invalid());
            }
            if !drained(){return Ok(false);}
            self.socket.queue(RETIRED,old,None,&[])?;
            // Never buffer an old response/ACK into a subsequent view; a
            // short/incomplete send closes the entire document transport.
            if !self.socket.flush()?{return Err(io::ErrorKind::WouldBlock.into());}
            self.rotation_registered=None;
            self.rotation_retiring=None;
            self.rotation_retired=Some(old);
            Ok(true)
        })();
        if result.is_err(){self.socket.close();}
        result
    }

    /// Called only after exact fresh RFM1 attachment with no prior owners
    /// remaining. Early Register during drain is a transport fault.
    #[allow(dead_code)]
    pub(super) fn poll_rotated_register(&mut self,expected:View)->io::Result<bool>{
        let result=(||{
            if self.rotation_retiring.is_some() || self.rotation_registered.is_some()
                || self.rotation_retired.is_some_and(|old|old.document!=expected.document || old.modal>=expected.modal)
            {return Err(Buffer::invalid());}
            match self.socket.read(true)? {
                None=>Ok(false),
                Some(Packet {tag:REGISTER,view,..}) if view==expected=>{self.rotation_registered=Some(view); Ok(true)},
                _=>Err(Buffer::invalid()),
            }
        })();
        if result.is_err(){self.socket.close();}
        result
    }

    pub(super) fn save_peer_alive(&mut self) -> io::Result<bool> {
        // Observe EOF, a queued command, or even a partial command, not just
        // idle writability. No subsequent byte extends this in-flight scope.
        Ok(self.socket.read(true)?.is_none() && self.socket.used == 0)
    }
    pub(super) fn answer_saved(&mut self,g:Gesture,result:NativeCreateResult) -> io::Result<()> {
        if self.rotation_retiring.is_some(){self.socket.close();return Err(Buffer::invalid());}
        let data=serde_json::to_vec(&result.reply()).map_err(|_|Buffer::invalid())?;
        if !(1..=512).contains(&data.len()) || !data.is_ascii() {
            return Err(Buffer::invalid());
        }
        self.socket.queue(SAVED,g.view,Some(g.sequence),&data)?;
        if !self.socket.flush()? {return Err(io::ErrorKind::WouldBlock.into());}
        Ok(())
    }
    fn answer(&mut self, result: Answer) -> io::Result<()> {
        let gesture = result.request();
        if Some(gesture) != self.pending {
            return Err(Buffer::invalid());
        }
        match result {
            Answer::Selected { path, .. } if exact_path(&path) => self.socket.queue(
                SELECTED,
                gesture.view,
                Some(gesture.sequence),
                path.as_bytes(),
            )?,
            Answer::Selected { .. } | Answer::Cancelled { .. } => {
                self.socket
                    .queue(CANCELLED, gesture.view, Some(gesture.sequence), &[])?
            }
        }
        self.pending = None;
        Ok(())
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::{
        arm::Arm,
        folder_picker_channel::{NativeChoice, PickerNative},
        picker_owner::Picker,
    };
    use std::io::{PipeReader, PipeWriter, pipe};
    use std::os::fd::AsRawFd;
    type Flow = NativeBrowse<PipeReader, PipeWriter>;
    type Host = PickerNative<PipeReader, PipeWriter>;

    fn nz(n: u64) -> NonZeroU64 {
        NonZeroU64::new(n).unwrap()
    }
    fn gesture(n: u64) -> Gesture {
        Gesture {
            view: View {
                document: nz(4),
                modal: nz(7),
            },
            sequence: nz(n),
        }
    }
    fn owner() -> VerifiedDashboardSession {
        VerifiedDashboardSession::from_verified_digest([5; 32])
    }
    fn peers() -> (Flow, Host, Arm, ServiceLink, HostLink) {
        let (si, no) = pipe().unwrap();
        let (ni, so) = pipe().unwrap();
        for fd in [
            si.as_raw_fd(),
            no.as_raw_fd(),
            ni.as_raw_fd(),
            so.as_raw_fd(),
        ] {
            // SAFETY: fixture retained unique descriptor, lifetime unchanged.
            unsafe {
                let flags = libc::fcntl(fd, libc::F_GETFL);
                assert!(flags >= 0);
                assert_eq!(libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK), 0);
            }
        }
        let (s, n) = UnixStream::pair().unwrap();
        let (a, b) = UnixStream::pair().unwrap();
        let picker = Picker::new(Arm::new(s, false).unwrap(), si, so, [11; 16]);
        (
            NativeBrowse::bind(picker, owner(), gesture(1).view),
            PickerNative::new(ni, no),
            Arm::new(n, true).unwrap(),
            ServiceLink::new(a).unwrap(),
            HostLink::new(b).unwrap(),
        )
    }

    fn bound(host: &mut HostLink, g: Gesture, id: u64) -> Key {
        let recorded = Key {
            generation: [11; 16],
            serial: id,
        };
        assert_eq!(host.poll_reply().unwrap(), Some(Reply::Bound(g, recorded)));
        recorded
    }

    #[test]
    fn real_private_command_cancel_then_next_command_exactly_reuses_pair() {
        let (mut flow, mut native, mut arm, mut service, mut host) = peers();
        let who = Some(owner());
        let now = Instant::now();
        for number in 1..=2 {
            let request = gesture(number);
            host.browse(request).unwrap();
            assert!(host.poll_reply().unwrap().is_none());
            service.tick(&mut flow, who, now).unwrap();
            assert!(native.poll_request().unwrap().is_none());
            let offer = arm.step().unwrap().unwrap();
            assert_eq!(offer, bound(&mut host, request, number));
            arm.acknowledge_from_native(offer).unwrap();
            assert!(arm.step().unwrap().is_none());
            service.tick(&mut flow, who, now).unwrap();
            let ready = native.poll_request().unwrap().unwrap();
            native.answer(ready, NativeChoice::Cancelled).unwrap();
            assert!(native.flush_reply().unwrap());
            service.tick(&mut flow, who, now).unwrap();
            assert_eq!(host.poll_reply().unwrap(), Some(Reply::Cancelled(request)));
            assert!(host.poll_reply().unwrap().is_none());
        }
    }

    #[test]
    fn retire_while_waiting_does_not_need_native_chooser_callback() {
        let (mut flow, mut native, mut arm, mut service, mut host) = peers();
        let who = Some(owner());
        let now = Instant::now();
        let request = gesture(1);
        host.browse(request).unwrap();
        assert!(host.poll_reply().unwrap().is_none());
        service.tick(&mut flow, who, now).unwrap();
        let offer = arm.step().unwrap().unwrap();
        assert_eq!(offer, bound(&mut host, request, 1));
        arm.acknowledge_from_native(offer).unwrap();
        assert!(arm.step().unwrap().is_none());
        service.tick(&mut flow, who, now).unwrap();
        assert!(native.poll_request().unwrap().is_some());
        host.retire_view(request.view).unwrap();
        assert!(host.poll_reply().unwrap().is_none());
        service.tick(&mut flow, who, now).unwrap();
        assert_eq!(host.poll_reply().unwrap(), Some(Reply::Cancelled(request)));
        assert!(host.poll_reply().unwrap().is_none());
        // The same old scope cannot gain fresh native access after retirement.
        host.browse(gesture(2)).unwrap();
        assert!(host.poll_reply().unwrap().is_none());
        service.tick(&mut flow, who, now).unwrap();
        assert_eq!(
            host.poll_reply().unwrap(),
            Some(Reply::Unavailable(gesture(2)))
        );
    }

    #[test]
    fn only_private_authenticated_owner_receives_the_exact_selected_result() {
        let (mut flow, mut native, mut arm, mut service, mut host) = peers();
        let now = Instant::now();
        let who = Some(owner());
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("explicit selection");
        std::fs::create_dir(&path).unwrap();
        host.browse(gesture(1)).unwrap();
        assert!(host.poll_reply().unwrap().is_none());
        service.tick(&mut flow, who, now).unwrap();
        let a = arm.step().unwrap().unwrap();
        assert_eq!(a, bound(&mut host, gesture(1), 1));
        arm.acknowledge_from_native(a).unwrap();
        arm.step().unwrap();
        service.tick(&mut flow, who, now).unwrap();
        let pending = native.poll_request().unwrap().unwrap();
        native
            .answer(pending, NativeChoice::Selected(&path))
            .unwrap();
        native.flush_reply().unwrap();
        service.tick(&mut flow, who, now).unwrap();
        assert_eq!(
            host.poll_reply().unwrap(),
            Some(Reply::Selected(
                gesture(1),
                path.to_str().unwrap().to_owned()
            ))
        );
        hosted_constructor_does_not_take_http_cookie();
    }
    fn hosted_constructor_does_not_take_http_cookie() {
        // Construction receives only an already-bound private Unix socket,
        // not a cookie, HTTP stream, request header or path.
        let _: fn(UnixStream) -> io::Result<ServiceLink> = ServiceLink::new;
    }
    #[test]
    fn path_bearing_command_and_stale_reply_are_refused_before_interpretation() {
        let (raw, bound) = UnixStream::pair().unwrap();
        let mut sender = Buffer::new(raw).unwrap();
        let mut receiver = Buffer::new(bound).unwrap();
        sender
            .queue(
                BROWSE,
                gesture(1).view,
                Some(nz(1)),
                b"/fixture-not-valid-input",
            )
            .unwrap();
        sender.flush().unwrap();
        assert!(receiver.read(true).is_err());
        let (raw, bound) = UnixStream::pair().unwrap();
        let mut old = Buffer::new(raw).unwrap();
        let mut host = HostLink::new(bound).unwrap();
        host.browse(gesture(2)).unwrap();
        old.queue(CANCELLED, gesture(1).view, Some(nz(1)), &[])
            .unwrap();
        old.flush().unwrap();
        assert!(host.poll_reply().is_err());
    }
    #[test]
    #[ignore = "requires disposable exact config profile"]
    fn genuine_picked_folder_is_the_only_path_for_a_typed_alias_save() {
        use relai_rust::normal_config::{ConfigLocation,dashboard_workspace::WorkspaceUpsertErrorKind};
        let profile=std::path::PathBuf::from(std::env::var_os("RELAI_TYPED_SAVE_PROFILE").expect("owned fixture"));
        assert!(profile.is_absolute() && profile.file_name().unwrap().to_str().unwrap().starts_with("typed-save-owned-"));
        let location=ConfigLocation::from_process().unwrap();
        let cp=profile.join("config.json");
        assert_eq!(location.config_path(),cp);
        let chosen=profile.join("chosen folder");
        std::fs::create_dir(&chosen).unwrap();
        let before=std::fs::read(&cp).unwrap();
        let scenario=std::env::var("RELAI_TYPED_SAVE_CASE").unwrap();
        let (mut flow,mut native,mut arm,mut service,mut host)=peers();
        let now=Instant::now();
        let first=gesture(1);
        host.browse(first).unwrap();
        assert!(host.poll_reply().unwrap().is_none());
        service.tick(&mut flow,Some(owner()),now).unwrap();
        let offer=arm.step().unwrap().unwrap();
        assert_eq!(offer,bound(&mut host,first,1));
        arm.acknowledge_from_native(offer).unwrap(); arm.step().unwrap();
        service.tick(&mut flow,Some(owner()),now).unwrap();
        let pending=native.poll_request().unwrap().unwrap();
        native.answer(pending,NativeChoice::Selected(&chosen)).unwrap();
        assert!(native.flush_reply().unwrap());
        service.tick(&mut flow,Some(owner()),now).unwrap();
        assert_eq!(host.poll_reply().unwrap(),Some(Reply::Selected(first,chosen.to_str().unwrap().to_owned())));
        let alias=match scenario.as_str() {"path"=>"../../other","alias"=>"__proto__",_=>"user.project"};
        let mut g=gesture(2);
        let who=if scenario=="cookie"{VerifiedDashboardSession::from_verified_digest([19;32])}else{owner()};
        if scenario=="view"{g.view.modal=nz(8);}
        let at=if scenario=="old"{now+std::time::Duration::from_secs(46)}else{now};
        let result=flow.take_save_alias(g,who,alias,&profile,at);
        if !matches!(scenario.as_str(),"ok"|"swapped"){
            assert!(result.is_err());
            assert_eq!(std::fs::read(&cp).unwrap(),before);
            assert!(!cp.with_extension("json.bak").exists());
            return;
        }
        let op=result.ok().unwrap();
        assert!(flow.take_save_alias(g,who,alias,&profile,at).is_err());
        if scenario=="swapped"{
            std::fs::rename(&chosen,profile.join("moved")).unwrap();
            std::fs::create_dir(&chosen).unwrap();
            assert_eq!(op.persist(&location).unwrap_err().kind,WorkspaceUpsertErrorKind::Scope);
            assert_eq!(std::fs::read(&cp).unwrap(),before);
            assert!(!cp.with_extension("json.bak").exists());
        }else{
            assert_eq!(op.persist(&location).unwrap().workspace().path,chosen.to_str().unwrap());
            let after:serde_json::Value=serde_json::from_slice(&std::fs::read(&cp).unwrap()).unwrap();
            assert_eq!(after["workspaces"]["user.project"]["sourcePaths"],serde_json::json!([chosen]));
            assert_eq!(std::fs::read(cp.with_extension("json.bak")).unwrap(),before);
        }
    }
}

#[cfg(test)]
#[path = "rotation_service_barrier_tests.rs"]
mod rotation_service_barrier_tests;
