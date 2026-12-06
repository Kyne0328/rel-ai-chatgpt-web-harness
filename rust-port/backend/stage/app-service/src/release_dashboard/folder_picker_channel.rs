//! Narrow private pipe framing for Linux's managed folder picker. No pipe
//! inheritance, GTK, HTTP, credential, file lookup, or startup side effects.
//!
//! Two owned anonymous directions: service writes requests, native writes
//! results. Stdout readiness and stdin EOF are not part of this protocol. The
//! adapter must supply nonblocking I/O on an event-loop thread (or use an owned
//! I/O worker). Once either direction is invalid or closes, both are dropped;
//! there is no recovery or resynchronization within that listener generation.

use std::{
    fmt,
    io::{self, Read, Write},
    path::Path,
};

const MAGIC: &[u8; 4] = b"RFP1";
const HEADER_BYTES: usize = 31;
const PATH_BYTES: usize = 4096;
const FRAME_BYTES: usize = HEADER_BYTES + PATH_BYTES;
const PICK: u8 = 1;
const SELECTED: u8 = 2;
const CANCELLED: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerPipeError {
    Closed,
    Truncated,
    InvalidFrame,
    WrongCorrelation,
    Busy,
    InvalidSelection,
    Io,
}

impl fmt::Display for PickerPipeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Closed => "The private folder picker channel is closed.",
            Self::Truncated => "The private folder picker reply was interrupted.",
            Self::InvalidFrame => "The private folder picker sent an invalid frame.",
            Self::WrongCorrelation => "The folder picker response is not current.",
            Self::Busy => "A folder chooser is already pending.",
            Self::InvalidSelection => "Choose one supported local folder.",
            Self::Io => "The private folder picker channel is unavailable.",
        })
    }
}

impl std::error::Error for PickerPipeError {}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Correlation {
    generation: [u8; 16],
    serial: u64,
}

/// An opaque request yielded only by the native channel on its owned input.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PickWorkspaceFolder(Correlation);

impl PickWorkspaceFolder {
    pub fn serial(self) -> u64 {
        self.0.serial
    }
}

/// Only a visible owner's explicit local chooser result belongs here.
pub enum NativeChoice<'a> {
    Selected(&'a Path),
    Cancelled,
}

/// Received privately by the service; not evidence of an authenticated
/// Dashboard or reusable authority. The approval broker handles those checks.
pub enum PickerReply {
    Selected(String),
    Cancelled,
}

pub struct PickerService<R, W> {
    wire: Wire<R, W>,
    generation: [u8; 16],
    last_serial: u64,
    awaiting: Option<Correlation>,
}

impl<R: Read, W: Write> PickerService<R, W> {
    /// `generation` is the same fresh private value as the service's local
    /// folder approval broker; callers cannot supply it through HTTP.
    pub fn new(reply_input: R, request_output: W, generation: [u8; 16]) -> Self {
        Self {
            wire: Wire::new(reply_input, request_output),
            generation,
            last_serial: 0,
            awaiting: None,
        }
    }

    pub fn request_pick(&mut self, serial: u64) -> Result<(), PickerPipeError> {
        self.wire.ensure_open()?;
        if self.awaiting.is_some() {
            return Err(PickerPipeError::Busy);
        }
        if serial <= self.last_serial {
            return Err(PickerPipeError::WrongCorrelation);
        }
        let key = Correlation {
            generation: self.generation,
            serial,
        };
        self.wire.queue(
            Header {
                kind: PICK,
                key,
                count: 0,
            },
            &[],
        );
        self.last_serial = serial;
        self.awaiting = Some(key);
        Ok(())
    }

    /// `Ok(false)` means retry when writable. A partial write is not a sent
    /// request, and a reply cannot clear the in-progress write.
    pub fn flush_request(&mut self) -> Result<bool, PickerPipeError> {
        self.wire.flush()
    }

    pub fn poll_reply(&mut self) -> Result<Option<PickerReply>, PickerPipeError> {
        let queued = self.wire.has_output();
        let Some(frame) = self.wire.read(Direction::Reply)? else {
            return Ok(None);
        };
        if self.awaiting != Some(frame.header.key) || queued {
            self.close();
            return Err(PickerPipeError::WrongCorrelation);
        }
        let reply = match frame.header.kind {
            CANCELLED => PickerReply::Cancelled,
            SELECTED => match local_spelling(frame.payload) {
                Some(path) => PickerReply::Selected(path.to_owned()),
                None => {
                    self.close();
                    return Err(PickerPipeError::InvalidFrame);
                }
            },
            _ => unreachable!("direction checked by the frame reader"),
        };
        self.awaiting = None;
        Ok(Some(reply))
    }

    pub fn verify_idle(&mut self) -> Result<(), PickerPipeError> {
        let result = if self.awaiting.is_some() || self.wire.received != 0 || self.wire.has_output()
        {
            Err(PickerPipeError::WrongCorrelation)
        } else if let Some((input, _)) = self.wire.ends.as_mut() {
            let mut one = [0];
            match input.read(&mut one) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(()),
                Ok(0) => Err(PickerPipeError::Closed),
                Ok(_) => Err(PickerPipeError::WrongCorrelation),
                Err(_) => Err(PickerPipeError::Io),
            }
        } else {
            Err(PickerPipeError::Closed)
        };
        if result.is_err() {
            self.close();
        }
        result
    }

    /// Cancel the pending generation on a lifecycle loss or picker timeout.
    /// Do not reuse this channel to recover a possibly late native completion.
    pub fn close(&mut self) {
        self.awaiting = None;
        self.wire.close();
    }
}

pub struct PickerNative<R, W> {
    wire: Wire<R, W>,
    private_generation: Option<[u8; 16]>,
    last_serial: u64,
    active: Option<Correlation>,
}

impl<R: Read, W: Write> PickerNative<R, W> {
    /// The first validated request from the one owned, freshly paired service
    /// channel fixes the generation. Nothing received by the renderer can
    /// initialize or replace it.
    pub fn new(request_input: R, reply_output: W) -> Self {
        Self {
            wire: Wire::new(request_input, reply_output),
            private_generation: None,
            last_serial: 0,
            active: None,
        }
    }

    pub fn poll_request(&mut self) -> Result<Option<PickWorkspaceFolder>, PickerPipeError> {
        let Some(frame) = self.wire.read(Direction::Request)? else {
            return Ok(None);
        };
        let key = frame.header.key;
        if self.active.is_some()
            || key.serial <= self.last_serial
            || self
                .private_generation
                .is_some_and(|value| value != key.generation)
        {
            self.close();
            return Err(PickerPipeError::WrongCorrelation);
        }
        self.private_generation = Some(key.generation);
        self.last_serial = key.serial;
        self.active = Some(key);
        Ok(Some(PickWorkspaceFolder(key)))
    }

    /// A stale native callback cannot replace a different current request.
    /// Invalid native path bytes fail locally; the caller may send Cancelled.
    pub fn answer(
        &mut self,
        request: PickWorkspaceFolder,
        choice: NativeChoice<'_>,
    ) -> Result<(), PickerPipeError> {
        self.wire.ensure_open()?;
        if self.active != Some(request.0) {
            return Err(PickerPipeError::WrongCorrelation);
        }
        if self.wire.has_output() {
            return Err(PickerPipeError::Busy);
        }
        let (kind, payload) = match choice {
            NativeChoice::Cancelled => (CANCELLED, &[][..]),
            NativeChoice::Selected(path) => {
                let spelling = path
                    .to_str()
                    .filter(|path| local_spelling(path.as_bytes()).is_some())
                    .ok_or(PickerPipeError::InvalidSelection)?;
                (SELECTED, spelling.as_bytes())
            }
        };
        self.wire.queue(
            Header {
                kind,
                key: request.0,
                count: payload.len(),
            },
            payload,
        );
        Ok(())
    }

    pub fn flush_reply(&mut self) -> Result<bool, PickerPipeError> {
        let queued = self.wire.has_output();
        let complete = self.wire.flush()?;
        if queued && complete {
            self.active = None;
        }
        Ok(complete)
    }

    pub fn close(&mut self) {
        self.active = None;
        self.wire.close();
    }
}

fn local_spelling(bytes: &[u8]) -> Option<&str> {
    let value = std::str::from_utf8(bytes).ok()?;
    // No URI or nonportable byte representation enters the protocol. The
    // approval broker still enforces exact representability and create scope.
    (bytes.len() <= PATH_BYTES && value.starts_with('/') && !value.chars().any(char::is_control))
        .then_some(value)
}

#[derive(Clone, Copy)]
enum Direction {
    Request,
    Reply,
}

#[derive(Clone, Copy)]
struct Header {
    kind: u8,
    key: Correlation,
    count: usize,
}

impl Header {
    // Little endian, fixed width. The only variable payload is a UTF-8 local
    // path in a native Selected reply. No request data beyond correlation.
    fn encode(self, target: &mut [u8; FRAME_BYTES]) {
        target[..4].copy_from_slice(MAGIC);
        target[4] = self.kind;
        target[5..21].copy_from_slice(&self.key.generation);
        target[21..29].copy_from_slice(&self.key.serial.to_le_bytes());
        target[29..31].copy_from_slice(&(self.count as u16).to_le_bytes());
    }

    fn decode(bytes: &[u8; FRAME_BYTES], dir: Direction) -> Result<Self, PickerPipeError> {
        let generation = bytes[5..21].try_into().expect("fixed 16-byte field");
        let serial = u64::from_le_bytes(bytes[21..29].try_into().expect("fixed 8-byte field"));
        let count =
            u16::from_le_bytes(bytes[29..31].try_into().expect("fixed 2-byte field")) as usize;
        let kind = bytes[4];
        let valid = match (dir, kind) {
            (Direction::Request, PICK) | (Direction::Reply, CANCELLED) => count == 0,
            (Direction::Reply, SELECTED) => (1..=PATH_BYTES).contains(&count),
            _ => false,
        };
        if &bytes[..4] != MAGIC || serial == 0 || !valid {
            return Err(PickerPipeError::InvalidFrame);
        }
        Ok(Self {
            kind,
            key: Correlation { generation, serial },
            count,
        })
    }
}

struct Frame<'a> {
    header: Header,
    payload: &'a [u8],
}
struct Outgoing {
    bytes: [u8; FRAME_BYTES],
    used: usize,
    end: usize,
}

struct Wire<R, W> {
    // Each end is owned here, not a borrowed arbitrary descriptor. On an
    // error both are released, including when only one input reports EOF.
    ends: Option<(R, W)>,
    incoming: [u8; FRAME_BYTES],
    received: usize,
    header: Option<Header>,
    outgoing: Option<Outgoing>,
}

impl<R: Read, W: Write> Wire<R, W> {
    fn new(input: R, output: W) -> Self {
        Self {
            ends: Some((input, output)),
            incoming: [0; FRAME_BYTES],
            received: 0,
            header: None,
            outgoing: None,
        }
    }

    fn ensure_open(&self) -> Result<(), PickerPipeError> {
        self.ends
            .as_ref()
            .map(|_| ())
            .ok_or(PickerPipeError::Closed)
    }

    fn close(&mut self) {
        self.ends = None;
        self.outgoing = None;
        self.header = None;
        self.received = 0;
        self.incoming.fill(0);
    }

    fn has_output(&self) -> bool {
        self.outgoing.is_some()
    }

    fn queue(&mut self, header: Header, payload: &[u8]) {
        let end = HEADER_BYTES + payload.len();
        let mut bytes = [0; FRAME_BYTES];
        header.encode(&mut bytes);
        bytes[HEADER_BYTES..end].copy_from_slice(payload);
        self.outgoing = Some(Outgoing {
            bytes,
            used: 0,
            end,
        });
    }

    fn flush(&mut self) -> Result<bool, PickerPipeError> {
        let result = self.flush_current();
        if result.is_err() {
            self.close();
        }
        result
    }

    fn flush_current(&mut self) -> Result<bool, PickerPipeError> {
        let (_, output) = self.ends.as_mut().ok_or(PickerPipeError::Closed)?;
        if let Some(queued) = &mut self.outgoing {
            while queued.used < queued.end {
                let slice = &queued.bytes[queued.used..queued.end];
                match output.write(slice) {
                    Ok(count) if (1..=slice.len()).contains(&count) => queued.used += count,
                    Ok(_) => return Err(PickerPipeError::Io),
                    Err(error) if retry(&error) => return Ok(false),
                    Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                        return Err(PickerPipeError::Closed);
                    }
                    Err(_) => return Err(PickerPipeError::Io),
                }
            }
            // System pipes have no user-space flush buffer, but a wrapped
            // writer must settle it before declaring the frame published.
            match output.flush() {
                Ok(()) => self.outgoing = None,
                Err(error) if retry(&error) => return Ok(false),
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                    return Err(PickerPipeError::Closed);
                }
                Err(_) => return Err(PickerPipeError::Io),
            }
        }
        Ok(true)
    }

    fn read(&mut self, direction: Direction) -> Result<Option<Frame<'_>>, PickerPipeError> {
        let header = match self.read_current(direction) {
            Ok(header) => header,
            Err(error) => {
                self.close();
                return Err(error);
            }
        };
        Ok(header.map(|header| Frame {
            header,
            payload: &self.incoming[HEADER_BYTES..HEADER_BYTES + header.count],
        }))
    }

    fn read_current(&mut self, direction: Direction) -> Result<Option<Header>, PickerPipeError> {
        let (input, _) = self.ends.as_mut().ok_or(PickerPipeError::Closed)?;
        loop {
            let end = HEADER_BYTES + self.header.map_or(0, |header| header.count);
            if self.received == end {
                if let Some(header) = self.header.take() {
                    self.received = 0;
                    return Ok(Some(header));
                }
                self.header = Some(Header::decode(&self.incoming, direction)?);
                continue;
            }
            // Never read more than the current header/frame, including when
            // the producer or operating system coalesces multiple writes.
            let slice = &mut self.incoming[self.received..end];
            match input.read(slice) {
                Ok(0) if self.received == 0 => return Err(PickerPipeError::Closed),
                Ok(0) => return Err(PickerPipeError::Truncated),
                Ok(count) if count <= slice.len() => self.received += count,
                Ok(_) => return Err(PickerPipeError::Io),
                Err(error) if retry(&error) => return Ok(None),
                Err(_) => return Err(PickerPipeError::Io),
            }
        }
    }
}

fn retry(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::RefCell,
        io::{Cursor, pipe, sink},
        rc::Rc,
    };

    const GENERATION: [u8; 16] = [17; 16];
    const SELECTED_PATH: &str = "/disposable/chosen folder";

    fn fixture_frame(kind: u8, generation: [u8; 16], serial: u64, payload: &[u8]) -> Vec<u8> {
        [
            b"RFP1".as_slice(),
            &[kind],
            &generation,
            &serial.to_le_bytes(),
            &(payload.len() as u16).to_le_bytes(),
            payload,
        ]
        .concat()
    }

    struct Fragmented {
        bytes: Cursor<Vec<u8>>,
        would_block: bool,
    }

    impl Read for Fragmented {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            self.would_block = !self.would_block;
            if self.would_block {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let max = bytes.len().min(3);
            self.bytes.read(&mut bytes[..max])
        }
    }

    #[derive(Clone, Default)]
    struct Buffered(Rc<RefCell<Vec<u8>>>);

    impl Write for Buffered {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.borrow_mut().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct PartialWrite {
        bytes: Buffered,
        interrupted: bool,
        deferred_flush: bool,
    }

    impl Write for PartialWrite {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.interrupted = !self.interrupted;
            if self.interrupted {
                return Err(io::ErrorKind::Interrupted.into());
            }
            self.bytes.write(&bytes[..bytes.len().min(2)])
        }

        fn flush(&mut self) -> io::Result<()> {
            self.deferred_flush = !self.deferred_flush;
            if self.deferred_flush {
                Err(io::ErrorKind::WouldBlock.into())
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn actual_anonymous_directions_keep_lifecycle_eof_and_startup_separate() {
        let (native_request, service_request) = pipe().unwrap();
        let (service_reply, native_reply) = pipe().unwrap();
        // Independent controls stand in for the unchanged ready and managed
        // EOF transport. No actual subprocess or installed profile here.
        let (mut launch_in, mut launch_out) = pipe().unwrap();
        let (mut lifecycle_in, lifecycle_out) = pipe().unwrap();
        let ready = b"{\"port\":12345,\"bootstrap\":\"only-synthetic-ready-proof-12345\"}\n";
        launch_out.write_all(ready).unwrap();
        drop(launch_out);
        let mut startup = Vec::new();
        launch_in.read_to_end(&mut startup).unwrap();
        assert_eq!(startup, ready);

        let mut service = PickerService::new(service_reply, service_request, GENERATION);
        let mut native = PickerNative::new(native_request, native_reply);
        service.request_pick(11).unwrap();
        assert_eq!(service.request_pick(12), Err(PickerPipeError::Busy));
        assert!(service.flush_request().unwrap());
        let request = native.poll_request().unwrap().unwrap();
        assert_eq!(request.serial(), 11);
        native
            .answer(request, NativeChoice::Selected(Path::new(SELECTED_PATH)))
            .unwrap();
        assert_eq!(
            native.answer(request, NativeChoice::Cancelled),
            Err(PickerPipeError::Busy)
        );
        assert!(native.flush_reply().unwrap());
        assert_eq!(
            native.answer(request, NativeChoice::Cancelled),
            Err(PickerPipeError::WrongCorrelation)
        );
        assert!(
            matches!(service.poll_reply().unwrap(), Some(PickerReply::Selected(path)) if path == SELECTED_PATH)
        );

        service.request_pick(12).unwrap();
        assert!(service.flush_request().unwrap());
        let next = native.poll_request().unwrap().unwrap();
        assert_eq!(next.serial(), 12);
        assert_eq!(
            native.answer(request, NativeChoice::Cancelled),
            Err(PickerPipeError::WrongCorrelation)
        );
        native.answer(next, NativeChoice::Cancelled).unwrap();
        assert!(native.flush_reply().unwrap());
        assert!(matches!(
            service.poll_reply().unwrap(),
            Some(PickerReply::Cancelled)
        ));

        service.request_pick(13).unwrap();
        assert!(service.flush_request().unwrap());
        native.close();
        assert!(matches!(service.poll_reply(), Err(PickerPipeError::Closed)));
        assert_eq!(service.request_pick(14), Err(PickerPipeError::Closed));
        // The separate EOF endpoint remains owned until released, unrelated
        // to the request/result transport and startup bytes.
        drop(lifecycle_out);
        assert_eq!(lifecycle_in.read(&mut [0u8; 1]).unwrap(), 0);
    }

    #[test]
    fn partial_reads_writes_and_interruption_preserve_exact_bytes_and_correlation() {
        let reply = fixture_frame(SELECTED, GENERATION, 1, SELECTED_PATH.as_bytes());
        let bytes = Buffered::default();
        let mut service = PickerService::new(
            Fragmented {
                bytes: Cursor::new(reply),
                would_block: false,
            },
            PartialWrite {
                bytes: bytes.clone(),
                interrupted: false,
                deferred_flush: false,
            },
            GENERATION,
        );
        service.request_pick(1).unwrap();
        assert!(!service.flush_request().unwrap());
        for _ in 0..64 {
            if service.flush_request().unwrap() {
                break;
            }
        }
        assert_eq!(*bytes.0.borrow(), fixture_frame(PICK, GENERATION, 1, b""));
        assert!(service.poll_reply().unwrap().is_none());
        let reply = (0..128).find_map(|_| service.poll_reply().unwrap());
        assert!(matches!(reply, Some(PickerReply::Selected(path)) if path == SELECTED_PATH));
        assert_eq!(
            service.request_pick(1),
            Err(PickerPipeError::WrongCorrelation)
        );
    }

    #[test]
    fn directional_parser_rejects_path_requests_malformed_sizes_and_truncated_eof() {
        for (bytes, expected) in [
            (
                fixture_frame(SELECTED, GENERATION, 1, b"/different"),
                PickerPipeError::InvalidFrame,
            ),
            (
                fixture_frame(PICK, GENERATION, 1, b"/inbound"),
                PickerPipeError::InvalidFrame,
            ),
            (
                fixture_frame(PICK, GENERATION, 0, b""),
                PickerPipeError::InvalidFrame,
            ),
            (
                fixture_frame(PICK, GENERATION, 1, b"")[..12].to_vec(),
                PickerPipeError::Truncated,
            ),
        ] {
            let mut native = PickerNative::new(Cursor::new(bytes), sink());
            assert_eq!(native.poll_request().err(), Some(expected));
            assert_eq!(native.poll_request().err(), Some(PickerPipeError::Closed));
        }
        let mut overlong = fixture_frame(SELECTED, GENERATION, 1, b"");
        overlong[29..31].copy_from_slice(&((PATH_BYTES + 1) as u16).to_le_bytes());
        let mut service = PickerService::new(Cursor::new(overlong), sink(), GENERATION);
        service.request_pick(1).unwrap();
        assert!(service.flush_request().unwrap());
        assert_eq!(
            service.poll_reply().err(),
            Some(PickerPipeError::InvalidFrame)
        );
        assert_eq!(service.request_pick(2), Err(PickerPipeError::Closed));

        let partial =
            fixture_frame(SELECTED, GENERATION, 1, b"/owned")[..HEADER_BYTES + 1].to_vec();
        let mut service = PickerService::new(Cursor::new(partial), sink(), GENERATION);
        service.request_pick(1).unwrap();
        assert!(service.flush_request().unwrap());
        assert_eq!(service.poll_reply().err(), Some(PickerPipeError::Truncated));
    }

    #[test]
    fn wrong_generation_replay_and_unsolicited_reply_close_instead_of_resyncing() {
        for (generation, serial) in [([24; 16], 1), (GENERATION, 2)] {
            let mut service = PickerService::new(
                Cursor::new(fixture_frame(SELECTED, generation, serial, b"/owned")),
                sink(),
                GENERATION,
            );
            service.request_pick(1).unwrap();
            assert!(service.flush_request().unwrap());
            assert_eq!(
                service.poll_reply().err(),
                Some(PickerPipeError::WrongCorrelation)
            );
            assert_eq!(service.request_pick(2), Err(PickerPipeError::Closed));
        }
        for (generation, serial) in [([24; 16], 2), (GENERATION, 1)] {
            let bytes = [
                fixture_frame(PICK, GENERATION, 1, b""),
                fixture_frame(PICK, generation, serial, b""),
            ]
            .concat();
            let mut native = PickerNative::new(Cursor::new(bytes), sink());
            let first = native.poll_request().unwrap().unwrap();
            native.answer(first, NativeChoice::Cancelled).unwrap();
            assert!(native.flush_reply().unwrap());
            assert_eq!(
                native.poll_request().err(),
                Some(PickerPipeError::WrongCorrelation)
            );
            assert_eq!(native.poll_request().err(), Some(PickerPipeError::Closed));
        }
        let mut service = PickerService::new(
            Cursor::new(fixture_frame(CANCELLED, GENERATION, 1, b"")),
            sink(),
            GENERATION,
        );
        assert_eq!(
            service.poll_reply().err(),
            Some(PickerPipeError::WrongCorrelation)
        );
        assert_eq!(service.flush_request(), Err(PickerPipeError::Closed));
    }

    #[test]
    fn invalid_native_path_never_serializes_and_bad_pipe_payload_is_terminal() {
        let capture = Buffered::default();
        let mut native = PickerNative::new(
            Cursor::new(fixture_frame(PICK, GENERATION, 5, b"")),
            capture.clone(),
        );
        let ticket = native.poll_request().unwrap().unwrap();
        for path in ["remote://owned", "/with\0nul", "relative"] {
            assert_eq!(
                native.answer(ticket, NativeChoice::Selected(Path::new(path))),
                Err(PickerPipeError::InvalidSelection)
            );
        }
        assert!(capture.0.borrow().is_empty());
        native.answer(ticket, NativeChoice::Cancelled).unwrap();
        assert!(native.flush_reply().unwrap());
        assert_eq!(
            *capture.0.borrow(),
            fixture_frame(CANCELLED, GENERATION, 5, b"")
        );

        let frame = fixture_frame(SELECTED, GENERATION, 1, b"/owned/\xff");
        let mut service = PickerService::new(Cursor::new(frame), sink(), GENERATION);
        service.request_pick(1).unwrap();
        assert!(service.flush_request().unwrap());
        assert_eq!(
            service.poll_reply().err(),
            Some(PickerPipeError::InvalidFrame)
        );
    }
}
