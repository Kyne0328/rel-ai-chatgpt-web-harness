//! Claim the measured native Portable launcher, never a public restart RPC.
use super::{LauncherPeer, duplicate_stream, live_launcher, refused, same_object};
use relai_config_domain::{ConfigLocation, PinnedWindowsDirectory, WindowsPortableRestartHold};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read, Write},
    os::windows::io::{AsRawHandle, OwnedHandle},
    ptr::null_mut,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
use windows_sys::Win32::System::{
    Console::{GetStdHandle, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
    Pipes::PeekNamedPipe,
};

pub struct NativePortableMain {
    _launcher: File,
    process: OwnedHandle,
    image: Vec<u16>,
    pid: u32,
    input: File,
    output: File,
    profile: ConfigLocation,
    startup: Option<WindowsPortableRestartHold>,
}

impl NativePortableMain {
    pub fn claim(profile: &ConfigLocation) -> io::Result<Self> {
        let exe = std::env::current_exe()?;
        if exe.file_name() != Some(OsStr::new("Rel.AI MCP.exe")) {
            return Err(refused());
        }
        let root = exe.parent().ok_or_else(refused)?;
        let mut main = PinnedWindowsDirectory::with_owned_profile(root, |_, _| {
            let peer = LauncherPeer::open(root, "relai-portable-owner.exe")?;
            for pipe in peer.pipes {
                // SAFETY: the native application will not pass its measured
                // Main endpoints into WebView or the HTTP service.
                if unsafe { SetHandleInformation(pipe, HANDLE_FLAG_INHERIT, 0) } == 0 {
                    return Err(refused());
                }
            }
            Ok(Self {
                _launcher: peer._image,
                process: peer.process,
                image: peer.native,
                pid: peer.pid,
                input: duplicate_stream(peer.pipes[0])?,
                output: duplicate_stream(peer.pipes[1])?,
                profile: profile.clone(),
                startup: None,
            })
        })?;
        let selection = format!(
            "{:x}",
            Sha256::digest(profile.windows_portable_claim()?.as_bytes())
        );
        let prefix = format!(
            "{{\"version\":1,\"installedBootstrap\":{{\"role\":\"windows-portable-native\",\"nativePid\":{},\"restartEpoch\":",
            std::process::id(),
        );
        let startup = main.read_line(Duration::from_secs(5))?;
        let epoch = startup
            .strip_prefix(prefix.as_bytes())
            .and_then(|rest| rest.strip_suffix(b"}}\n"))
            .ok_or_else(refused)?;
        let expected_epoch = if epoch == b"null" {
            None
        } else {
            let id = epoch
                .strip_prefix(b"\"")
                .and_then(|id| id.strip_suffix(b"\""))
                .ok_or_else(refused)?;
            if id.len() != 64
                || !id
                    .iter()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
            {
                return Err(refused());
            }
            Some(std::str::from_utf8(id).map_err(|_| refused())?)
        };
        if let Some(expected) = expected_epoch {
            // Acquire before the launcher can acknowledge our claim and
            // release its own pins. No gap is allowed before HTTP readiness.
            let pins = profile.hold_windows_portable_restart_epoch()?;
            if format!("{:x}", Sha256::digest(pins.epoch())) != expected {
                return Err(refused());
            }
            main.startup = Some(pins);
        }
        main.send(
            format!("{{\"phase\":\"claim\",\"version\":1,\"profileSha256\":\"{selection}\"}}\n")
                .as_bytes(),
        )?;
        main.expect(
            b"{\"phase\":\"claimed\",\"version\":1}\n",
            Duration::from_secs(5),
        )?;
        if let Some(expected) = expected_epoch
            && main.epoch()? != expected
        {
            return Err(refused());
        }
        Ok(main)
    }

    pub fn finish_startup(&mut self, running: bool) -> io::Result<()> {
        // A pristine first launch still needs explicit Start, not a bearer.
        if let Some(pins) = self.startup.as_ref() {
            if !running || !self.current() {
                return Err(refused());
            }
            pins.verify(&self.profile)?;
            self.startup = None;
        }
        Ok(())
    }

    pub fn current(&self) -> bool {
        let endpoints = [self.input.as_raw_handle(), self.output.as_raw_handle()];
        // SAFETY: borrow the real standard handle values; both duplicated
        // originals stay open. Never accept numeric handles from a frame.
        let unchanged = unsafe {
            same_object(GetStdHandle(STD_INPUT_HANDLE), endpoints[0])
                && same_object(GetStdHandle(STD_OUTPUT_HANDLE), endpoints[1])
        };
        unchanged && live_launcher(&self.process, &self.image, self.pid, endpoints)
    }

    pub fn epoch(&self) -> io::Result<String> {
        if !self.current() {
            return Err(refused());
        }
        let epoch = self.profile.windows_portable_restart_epoch()?;
        if !self.current() {
            return Err(refused());
        }
        Ok(format!("{:x}", Sha256::digest(epoch)))
    }

    /// The desktop invokes this only after its native user confirmation and
    /// the exact original service's owned idle drain. Consumes this actor.
    pub fn finish_restart(mut self, epoch: String) -> io::Result<()> {
        if self.epoch()? != epoch {
            return Err(refused());
        }
        self.send(format!("restart {epoch}\n").as_bytes())?;
        self.expect(b"restart accepted\n", Duration::from_secs(3))?;
        if self.epoch()? != epoch {
            return Err(refused());
        }
        Ok(())
    }

    fn send(&mut self, frame: &[u8]) -> io::Result<()> {
        if !self.current() {
            return Err(refused());
        }
        self.output.write_all(frame)?;
        self.output.flush()
    }

    fn expect(&mut self, expected: &[u8], timeout: Duration) -> io::Result<()> {
        if self.read_line(timeout)? != expected {
            return Err(refused());
        }
        Ok(())
    }

    fn read_line(&mut self, timeout: Duration) -> io::Result<Vec<u8>> {
        let deadline = Instant::now() + timeout;
        let mut position = 0;
        let mut bytes = [0u8; 512];
        while Instant::now() < deadline && self.current() {
            let mut available = 0u32;
            if unsafe {
                PeekNamedPipe(
                    self.input.as_raw_handle(),
                    null_mut(),
                    0,
                    null_mut(),
                    &mut available,
                    null_mut(),
                )
            } == 0
                || available as usize > bytes.len() - position
            {
                return Err(refused());
            }
            if available == 0 {
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            let n = self
                .input
                .read(&mut bytes[position..position + available as usize])?;
            if n == 0 {
                return Err(refused());
            }
            position += n;
            if let Some(end) = bytes[..position].iter().position(|&byte| byte == b'\n') {
                if end != position - 1 || Instant::now() >= deadline || !self.current() {
                    return Err(refused());
                }
                return Ok(bytes[..position].to_vec());
            }
        }
        Err(refused())
    }
}
