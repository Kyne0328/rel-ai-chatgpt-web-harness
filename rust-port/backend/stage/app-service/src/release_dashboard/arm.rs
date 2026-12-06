//! Detached fixed-width private handshake. Neither wire direction carries
//! a selected path, renderer input, cookie, or shell command.
use std::{
    io::{self, Read, Write},
    os::unix::net::UnixStream,
};

const SIZE: usize = 29;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Key {
    pub generation: [u8; 16],
    pub serial: u64,
}

pub(super) struct Arm {
    socket: Option<UnixStream>,
    native: bool,
    pending: Option<Key>,
    high: Option<Key>,
    receive: [u8; SIZE],
    count: usize,
    send: Option<([u8; SIZE], usize)>,
}

impl Arm {
    pub(super) fn new(socket: UnixStream, native: bool) -> io::Result<Self> {
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket: Some(socket),
            native,
            pending: None,
            high: None,
            receive: [0; SIZE],
            count: 0,
            send: None,
        })
    }
    pub(super) fn close(&mut self) {
        self.socket.take();
        self.pending = None;
        self.send = None;
        self.receive.fill(0);
        self.count = 0;
    }
    pub(super) fn expected(&self) -> Option<Key> {
        self.pending
    }

    pub(super) fn begin_service_offer(&mut self, key: Key) -> io::Result<()> {
        if self.native || self.pending.is_some() || !self.fresh(key) {
            return self.invalid();
        }
        self.clean()?;
        self.queue(1, key)?;
        self.pending = Some(key);
        self.high = Some(key);
        Ok(())
    }
    /// Exact host authorization was independently established before making
    /// this call. An HTTP request or an incoming Offer never proves it.
    pub(super) fn acknowledge_from_native(&mut self, key: Key) -> io::Result<()> {
        if !self.native || self.pending != Some(key) {
            return self.invalid();
        }
        self.pending = None;
        self.queue(2, key)
    }
    pub(super) fn step(&mut self) -> io::Result<Option<Key>> {
        let result = self.step_inner();
        if result.is_err() {
            self.close();
        }
        result
    }
    fn step_inner(&mut self) -> io::Result<Option<Key>> {
        let socket = self.socket.as_mut().ok_or(io::ErrorKind::BrokenPipe)?;
        if let Some((message, sent)) = self.send.as_mut() {
            while *sent < SIZE {
                match socket.write(&message[*sent..]) {
                    Ok(0) => return Err(io::ErrorKind::BrokenPipe.into()),
                    Ok(n) => *sent += n,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                    Err(e) => return Err(e),
                }
            }
            self.send = None;
        }
        if self.native && self.pending.is_some() {
            return Ok(None);
        }
        if !self.native && self.pending.is_none() {
            self.clean()?;
            return Ok(None);
        }
        while self.count < SIZE {
            match socket.read(&mut self.receive[self.count..]) {
                Ok(0) if self.count > 0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(0) => return Err(io::ErrorKind::BrokenPipe.into()),
                Ok(n) => self.count += n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                Err(e) => return Err(e),
            }
        }
        let opcode = if self.native { 1 } else { 2 };
        if self.receive[..4] != *b"RFA1" || self.receive[4] != opcode {
            return self.invalid();
        }
        let key = Key {
            generation: self.receive[5..21].try_into().unwrap(),
            serial: u64::from_le_bytes(self.receive[21..].try_into().unwrap()),
        };
        self.count = 0;
        self.receive.fill(0);
        if self.native {
            if !self.fresh(key) {
                return self.invalid();
            }
            self.pending = Some(key);
            self.high = Some(key);
        } else {
            if self.pending != Some(key) {
                return self.invalid();
            }
            self.pending = None;
        }
        self.clean()?;
        Ok(Some(key))
    }
    fn fresh(&self, key: Key) -> bool {
        key.generation != [0; 16]
            && key.serial != 0
            && self
                .high
                .is_none_or(|p| p.generation == key.generation && p.serial < key.serial)
    }
    fn queue(&mut self, op: u8, key: Key) -> io::Result<()> {
        if self.socket.is_none() || self.send.is_some() {
            return self.invalid();
        }
        let mut data = [0; SIZE];
        data[..4].copy_from_slice(b"RFA1");
        data[4] = op;
        data[5..21].copy_from_slice(&key.generation);
        data[21..].copy_from_slice(&key.serial.to_le_bytes());
        self.send = Some((data, 0));
        Ok(())
    }
    pub(super) fn clean(&mut self) -> io::Result<()> {
        let mut one = [0];
        let socket = self.socket.as_mut().ok_or(io::ErrorKind::BrokenPipe)?;
        let result = match socket.read(&mut one) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(()),
            Ok(0) => Err(io::ErrorKind::BrokenPipe.into()),
            Ok(_) => Err(io::ErrorKind::InvalidData.into()),
            Err(e) => Err(e),
        };
        if result.is_err() {
            self.close();
        }
        result
    }
    fn invalid<T>(&mut self) -> io::Result<T> {
        self.close();
        Err(io::ErrorKind::InvalidData.into())
    }
}
