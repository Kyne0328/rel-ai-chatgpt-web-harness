//! Private Windows named-pipe handoff from the supervised, authenticated HTTP
//! child to the desktop's Rust effects. The kernel attests the connecting child
//! PID; the child must also re-admit its live principal, Work, session and app
//! on every owner challenge. Neither a renderer nor a direct MCP/CLI caller
//! can select a target or mint a desktop-effect lease.
use crate::{
    computer_observe_windows::{Perception, VisualAction, WindowIdentity},
    desktop_action_turn::{DesktopAction, Request},
    desktop_native_effect::NativeEffect,
};
use relai_config_domain::ConfigLocation;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{ERROR_PIPE_CONNECTED, GetLastError, HANDLE, INVALID_HANDLE_VALUE},
    Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
    Storage::FileSystem::PIPE_ACCESS_DUPLEX,
    System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
        PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT, PeekNamedPipe,
    },
};
use zeroize::{Zeroize, Zeroizing};

mod idle_drain;
pub(crate) use idle_drain::IdleDrainReply;

const UNAVAILABLE: &str = "NATIVE_DESKTOP_TURN_UNAVAILABLE";
const INVALID: &str = "INVALID_TOOL_ARGUMENTS";
const REQUEST_LIMIT: u64 = 384 * 1024;
const REPLY_LIMIT: u64 = 256;
const TERMINAL_DELIVERY_LIMIT: Duration = Duration::from_secs(1);
const MAX_MS: u64 = 30_000;
const MAX_REPLY_BYTES: usize = 24 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NativeRequest {
    version: u8,
    request_id: String,
    workspace: String,
    action: String,
    arguments: Value,
    app: Option<String>,
    target: Option<WindowIdentity>,
    member: Option<Value>,
    max: Option<usize>,
    display_id: Option<String>,
    observation: Option<Value>,
    previous: Option<String>,
    timeout_ms: Option<u64>,
    poll_ms: Option<u64>,
    stable_ms: Option<u64>,
}

fn erase_json(value: &mut Value) {
    match value {
        Value::String(text) => text.zeroize(),
        Value::Array(values) => values.iter_mut().for_each(erase_json),
        Value::Object(values) => values.values_mut().for_each(erase_json),
        _ => {}
    }
}

impl Drop for NativeRequest {
    fn drop(&mut self) {
        erase_json(&mut self.arguments);
        if let Some(member) = &mut self.member { erase_json(member); }
        if let Some(observation) = &mut self.observation { erase_json(observation); }
    }
}

fn parse_action(action: &str) -> Option<DesktopAction> {
    use DesktopAction::*;
    Some(match action {
        "app_targets" => AppTargets,
        "clipboard_read" => ClipboardRead,
        "clipboard_write" => ClipboardWrite,
        "observe" => Observe,
        "screenshot" => Screenshot,
        "wait_for_change" => WaitForChange,
        "wait_for_stable" => WaitForStable,
        "activate" => Activate,
        "set_value" => SetValue,
        "move" => Move,
        "click" => Click,
        "double_click" => DoubleClick,
        "right_click" => RightClick,
        "drag" => Drag,
        "scroll" => Scroll,
        "type" => Type,
        "key" => Key,
        "hotkey" => Hotkey,
        _ => return None,
    })
}

fn select_effect<'a>(
    wire: &'a NativeRequest,
    deadline: Instant,
    canceled: &'a dyn Fn() -> bool,
) -> Result<(DesktopAction, NativeEffect<'a>), &'static str> {
    let action = parse_action(&wire.action).ok_or(INVALID)?;
    if action == DesktopAction::AppTargets {
        let args = wire.arguments.as_object().ok_or(INVALID)?;
        if args.keys().any(|key| key != "windowId") || wire.app.is_some()
            || wire.member.is_some() || wire.observation.is_some() || wire.max.is_some()
            || wire.display_id.is_some() || wire.previous.is_some()
            || wire.poll_ms.is_some() || wire.stable_ms.is_some()
        { return Err(INVALID); }
        let window_id = args.get("windowId").map(|value| value.as_str().ok_or(INVALID)).transpose()?;
        return Ok((action, NativeEffect::AppTargets {
            window_id, binding:wire.target.as_ref(),
            deadline:deadline.min(Instant::now() + Duration::from_secs(5)), canceled,
        }));
    }
    if matches!(action, DesktopAction::ClipboardRead | DesktopAction::ClipboardWrite) {
        return Ok((action, NativeEffect::Clipboard(wire.arguments.as_object().ok_or(INVALID)?)));
    }
    let app = wire.app.as_deref().filter(|value| !value.trim().is_empty()).ok_or(INVALID)?;
    let target = wire.target.as_ref().ok_or(INVALID)?;
    let effect = match action {
        DesktopAction::Observe | DesktopAction::Screenshot
        | DesktopAction::WaitForChange | DesktopAction::WaitForStable => {
            let kind = match action {
                DesktopAction::Observe => {
                    let perception = match wire.arguments["perception"].as_str().unwrap_or("auto") {
                        "auto" => Perception::Auto,
                        "hybrid" => Perception::Hybrid,
                        "semantic" => Perception::Uia,
                        _ => return Err(INVALID),
                    };
                    VisualAction::Observe { perception, max: wire.max.unwrap_or(120).min(300) }
                }
                DesktopAction::Screenshot => VisualAction::Screenshot,
                DesktopAction::WaitForChange => VisualAction::WaitForChange {
                    timeout_ms: wire.timeout_ms.unwrap_or(5_000).min(MAX_MS),
                    poll_ms: wire.poll_ms.unwrap_or(125).clamp(25,1_000),
                    previous: wire.previous.as_deref(),
                },
                DesktopAction::WaitForStable => VisualAction::WaitForStable {
                    timeout_ms: wire.timeout_ms.unwrap_or(5_000).min(MAX_MS),
                    poll_ms: wire.poll_ms.unwrap_or(125).clamp(25,1_000),
                    stable_ms: wire.stable_ms.unwrap_or(350).clamp(25,5_000),
                },
                _ => unreachable!(),
            };
            NativeEffect::Visual {
                app, target, display: wire.display_id.as_deref(), action:kind,
                deadline, canceled,
            }
        }
        DesktopAction::Activate => NativeEffect::Activate {
            app, target, member:wire.member.as_ref().ok_or(INVALID)?,
            max:wire.max.unwrap_or(120).min(300), deadline, canceled,
        },
        DesktopAction::SetValue => NativeEffect::SetValue {
            target, member:wire.member.as_ref().ok_or(INVALID)?,
            max:wire.max.unwrap_or(120).min(300),
            text:wire.arguments["value"].as_str().ok_or(INVALID)?,
            deadline, canceled,
        },
        DesktopAction::Move | DesktopAction::Click | DesktopAction::DoubleClick
        | DesktopAction::RightClick | DesktopAction::Drag | DesktopAction::Scroll =>
            NativeEffect::Pointer {
                app, target, verb:&wire.action, args:&wire.arguments,
                observation:wire.observation.as_ref(), deadline, canceled,
            },
        DesktopAction::Type | DesktopAction::Key | DesktopAction::Hotkey =>
            NativeEffect::Keyboard {
                app, target, verb:&wire.action, args:&wire.arguments, deadline, canceled,
            },
        _ => return Err(INVALID),
    };
    Ok((action,effect))
}

fn read_line<R: Read>(reader: &mut BufReader<R>, limit: u64) -> Result<Vec<u8>, &'static str> {
    let mut raw = Vec::new();
    let read = (&mut *reader).take(limit + 1).read_until(b'\n',&mut raw).map_err(|_| UNAVAILABLE)?;
    if read == 0 || read as u64 > limit || raw.last() != Some(&b'\n') { return Err(UNAVAILABLE); }
    raw.pop();
    if raw.last() == Some(&b'\r') { raw.pop(); }
    Ok(raw)
}

struct Exchange<'a, T> {
    pipe: &'a mut BufReader<T>,
    request_id: &'a str,
}
impl<T: Read + Write + AsRawHandle> Exchange<'_, T> {
    fn write_value(&mut self, mut frame: Value) -> Result<(), &'static str> {
        let output = Zeroizing::new(serde_json::to_vec(&frame).map_err(|_| UNAVAILABLE)?);
        erase_json(&mut frame);
        if output.len() > MAX_REPLY_BYTES { return Err(UNAVAILABLE); }
        self.pipe.get_mut().write_all(&output).map_err(|_| UNAVAILABLE)?;
        self.pipe.get_mut().write_all(b"\n").map_err(|_| UNAVAILABLE)
    }
    fn wait_for_terminal_delivery(&mut self, current: &dyn Fn() -> bool) -> bool {
        // DisconnectNamedPipe discards unread bytes; std File::flush cannot
        // drain a pipe, and FlushFileBuffers can wait forever for a hung peer.
        // The terminal-only delivery receipt is neither effect admission nor
        // another attempt. The existing stop can abandon a missing receipt.
        let expected = format!("{{\"phase\":\"received\",\"requestId\":\"{}\"}}\n", self.request_id);
        let mut received = 0;
        let mut bytes = [0u8; REPLY_LIMIT as usize];
        if expected.len() > bytes.len() || !self.pipe.buffer().is_empty() {
            return false;
        }
        let deadline = Instant::now() + TERMINAL_DELIVERY_LIMIT;
        let handle = self.pipe.get_ref().as_raw_handle();
        while received < expected.len() && current()
            && Instant::now() < deadline
        {
            let mut available = 0u32;
            // SAFETY: the live connected handle has a single server reader.
            // Peek only counts bytes; a disconnect makes the bounded read
            // fail instead of waiting for an incomplete peer frame.
            if unsafe {
                PeekNamedPipe(handle, std::ptr::null_mut(), 0, std::ptr::null_mut(),
                    &mut available, std::ptr::null_mut())
            } == 0 {
                return false;
            }
            let count = available as usize;
            if count == 0 {
                thread::sleep(Duration::from_millis(5));
                continue;
            }
            if count > expected.len() - received {
                return false;
            }
            let Ok(read) = self.pipe.get_mut().read(&mut bytes[received..received + count]) else {
                return false;
            };
            if read == 0 || bytes[received..received + read] != expected.as_bytes()[received..received + read] {
                return false;
            }
            received += read;
        }
        received == expected.len() && current()
    }
    fn challenge(&mut self, phase: &'static str) -> Result<(), &'static str> {
        self.write_value(json!({"phase":phase,"requestId":self.request_id}))?;
        let raw = Zeroizing::new(read_line(self.pipe,REPLY_LIMIT)?);
        let reply: Value = serde_json::from_slice(&raw).map_err(|_| UNAVAILABLE)?;
        if reply["requestId"] != self.request_id || reply["phase"] != phase
            || reply["ok"] != true {
            return Err(UNAVAILABLE);
        }
        Ok(())
    }
}

fn dispatch<T: Read + Write + AsRawHandle>(
    reader: &mut BufReader<T>,
    source: &ConfigLocation,
    current: &dyn Fn() -> bool,
    request_limit: u64,
    admitted: impl FnOnce(&NativeRequest) -> bool,
) -> Result<bool, &'static str> {
    if !current() { return Err(UNAVAILABLE); }
    let raw = Zeroizing::new(read_line(reader,request_limit)?);
    let frame: NativeRequest = serde_json::from_slice(&raw).map_err(|_| INVALID)?;
    if frame.version != 1 || frame.request_id.len() != 36
        || !frame.request_id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
        || frame.workspace.trim().is_empty() || frame.workspace.len() > 1_000
        || frame.action.len() > 64
        || !admitted(&frame)
        || !current() {
        return Err(INVALID);
    }
    let deadline = Instant::now() + Duration::from_millis(
        frame.timeout_ms.unwrap_or(8_000).clamp(1,MAX_MS)
    );
    let canceled = || !current();
    let (action,effect) = select_effect(&frame,deadline,&canceled)?;
    let request = Request::new(action,&frame.workspace,effect,deadline);
    let rpc = RefCell::new(Exchange {pipe:reader,request_id:&frame.request_id});
    let outcome = request.execute_native(
        source,
        &mut || {
            if canceled() { return Err(UNAVAILABLE); }
            rpc.borrow_mut().challenge("recheck")?;
            if canceled() { return Err(UNAVAILABLE); }
            Ok(&request)
        },
        &mut || rpc.borrow_mut().challenge("started"),
    );
    let reply = match outcome {
        Ok(value) => json!({"phase":"result","requestId":&frame.request_id,"ok":true,"result":value}),
        Err(error) => json!({"phase":"result","requestId":&frame.request_id,"ok":false,"error":error}),
    };
    let mut terminal = rpc.borrow_mut();
    if !current() { return Err(UNAVAILABLE); }
    terminal.write_value(reply)?;
    Ok(terminal.wait_for_terminal_delivery(current))
}

fn native_pipe_name() -> Result<String,String> {
    let mut random = [0u8; 32];
    // SAFETY: the system provider fills our private stack array. No pointer is
    // retained, and the provider handle is the documented null system handle.
    let result = unsafe {
        BCryptGenRandom(std::ptr::null_mut(),random.as_mut_ptr(),random.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG)
    };
    if result < 0 { return Err("Native action pipe could not be created".into()); }
    let name = format!(r"\\.\pipe\relai-native-{:08x}-{}",
        std::process::id(),
        random.iter().map(|b| format!("{b:02x}")).collect::<String>());
    random.zeroize();
    Ok(name)
}

fn open_effect_listener(name: &str) -> std::io::Result<File> {
    let wide:Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: the name is a fixed valid NUL-terminated UTF-16 local pipe name.
    // No permissive custom security attributes or remote clients are accepted.
    let handle: HANDLE = unsafe {
        CreateNamedPipeW(
            wide.as_ptr(), PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1, 256 * 1024, 256 * 1024, 0, std::ptr::null(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: one owned Win32 HANDLE, closed by File on thread exit.
    Ok(unsafe { File::from_raw_handle(handle) })
}

fn run_pipe(
    name:&str, profile:&ConfigLocation, pid:&AtomicU32, alive:&AtomicBool,
    ready:mpsc::Sender<bool>,
) {
    let file = match open_effect_listener(name) {
        Ok(file) => file,
        Err(_) => { let _ = ready.send(false); return; }
    };
    let handle = file.as_raw_handle();
    let _ = ready.send(true);
    let mut reader = BufReader::new(file);
    while alive.load(Ordering::Acquire) {
        let connected = unsafe { ConnectNamedPipe(handle,std::ptr::null_mut()) != 0
            || GetLastError() == ERROR_PIPE_CONNECTED };
        if !connected { break; }
        let mut remote_pid = 0u32;
        // The OS (never JSON) supplies the process ID on this connected handle.
        let trusted = unsafe { GetNamedPipeClientProcessId(handle,&mut remote_pid) != 0 }
            && remote_pid != 0 && remote_pid == pid.load(Ordering::Acquire)
            && alive.load(Ordering::Acquire);
        if trusted {
            let _ = dispatch(&mut reader,profile,&|| alive.load(Ordering::Acquire), REQUEST_LIMIT, |_| true);
        }
        // A previous client must not leave any buffered content for the next.
        reader = BufReader::new(reader.into_inner());
        // SAFETY: the connected handle stays owned until the listener exits.
        let _ = unsafe { DisconnectNamedPipe(handle) };
    }
}

pub(crate) struct ChildEffectPipe {
    name: String,
    pid: Arc<AtomicU32>,
    alive: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl ChildEffectPipe {
    pub(crate) fn start(source:ConfigLocation) -> Result<Self,String> {
        let name = native_pipe_name()?;
        let alive = Arc::new(AtomicBool::new(true));
        let pid = Arc::new(AtomicU32::new(0));
        let (ready_tx,ready_rx) = mpsc::channel();
        let thread_name = name.clone();
        let thread_alive = Arc::clone(&alive);
        let thread_pid = Arc::clone(&pid);
        let worker = thread::Builder::new().name("relai-native-desktop-effect".into())
            .spawn(move || run_pipe(&thread_name,&source,&thread_pid,&thread_alive,ready_tx))
            .map_err(|_| "Native action pipe could not be created".to_string())?;
        let mut result = Self {name,pid,alive,worker:Some(worker)};
        if ready_rx.recv_timeout(Duration::from_secs(2)).ok() != Some(true) {
            result.stop();
            return Err("Native action pipe could not start".into());
        }
        Ok(result)
    }

    pub(crate) fn name(&self) -> &str { &self.name }

    pub(crate) fn bind_child(&self, pid: u32) {
        self.pid.store(pid,Ordering::Release);
    }

    pub(crate) fn request_idle_drain(
        &self,
        input: &mut impl Write,
        timeout: Duration,
    ) -> Option<IdleDrainReply> {
        // Same exact supervised child as effects, but a separate bounded
        // response turn: an active effect may occupy its ordinary pipe.
        idle_drain::request(input, self.pid.load(Ordering::Acquire), timeout,
            || self.alive.load(Ordering::Acquire))
    }

    pub(crate) fn begin_stop(&self) {
        self.alive.store(false,Ordering::Release);
        // Wake a pending ConnectNamedPipe on the private local name. This
        // untrusted caller does not satisfy the kernel-attested child PID.
        let _ = OpenOptions::new().read(true).write(true).open(&self.name);
    }

    pub(crate) fn stop(&mut self) -> bool {
        self.begin_stop();
        let deadline = Instant::now() + Duration::from_millis(500);
        while self.worker.as_ref().is_some_and(|worker| !worker.is_finished())
            && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        if self.worker.as_ref().is_some_and(JoinHandle::is_finished) {
            if let Some(worker) = self.worker.take() { let _ = worker.join(); }
            true
        } else {
            // Do not block application shutdown behind delayed clipboard
            // rendering or a held third-party UIA provider.
            false
        }
    }
}
impl Drop for ChildEffectPipe {
    fn drop(&mut self) { let _ = self.stop(); }
}

#[cfg(feature = "desktop-clipboard-launcher-worker")]
mod launcher_worker;
#[cfg(feature = "desktop-native-portable-main")]
pub use launcher_worker::NativePortableMain;
#[cfg(feature = "desktop-clipboard-launcher-worker")]
pub use launcher_worker::{
    serve as serve_launcher_clipboard_worker, verify_launcher as verify_clipboard_launcher,
};

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_one_of_the_17_effects_has_an_exact_native_selector() {
        let actions = [
            "clipboard_read","clipboard_write","observe","screenshot","wait_for_change",
            "wait_for_stable","activate","set_value","move","click","double_click",
            "right_click","drag","scroll","type","key","hotkey",
        ];
        assert_eq!(actions.len(),17);
        for action in actions { assert!(parse_action(action).is_some(), "{action}"); }
        for action in ["","batch","approve_app","clipboard_read_more","OpenURL"] {
            assert!(parse_action(action).is_none(), "{action}");
        }
    }

    #[test]
    fn private_discovery_cannot_inject_approval_or_an_effect() {
        let frame = json!({"version":1,"requestId":"inert","workspace":"repo",
            "action":"app_targets","arguments":{"windowId":"41"}});
        let now = Instant::now();
        let canceled = || false;
        let parse = |value| serde_json::from_value::<NativeRequest>(value).unwrap();
        assert!(matches!(select_effect(&parse(frame.clone()), now, &canceled),
            Ok((DesktopAction::AppTargets, NativeEffect::AppTargets { window_id:Some("41"), .. }))));
        for key in ["approved","app","title","target","action","executablePath","observation"] {
            let mut invalid = frame.clone();
            invalid["arguments"][key] = json!("not authority");
            assert!(matches!(select_effect(&parse(invalid), now, &canceled), Err(INVALID)));
        }
        let mut altered = frame;
        altered["action"] = json!("screenshot");
        assert!(matches!(select_effect(&parse(altered), now, &canceled), Err(INVALID)));
    }

    #[test]
    fn unrelated_windows_process_identity_cannot_enter_native_effects() {
        let fixture = tempfile::tempdir().unwrap();
        let source = ConfigLocation::from_parts(
            fixture.path().to_path_buf(), fixture.path().to_path_buf(),
            Some(fixture.path().join("config.json").into_os_string()), None,
        ).unwrap();
        let mut pipe = ChildEffectPipe::start(source).unwrap();
        pipe.bind_child(std::process::id().wrapping_add(1));
        let _foreign = OpenOptions::new().read(true).write(true)
            .open(pipe.name()).unwrap();
        drop(_foreign);
        assert!(pipe.stop());
    }

    fn available(file: &File) -> Option<u32> {
        let mut count = 0;
        // SAFETY: check only queued byte count on our own client endpoint.
        (unsafe {
            PeekNamedPipe(file.as_raw_handle(), std::ptr::null_mut(), 0,
                std::ptr::null_mut(), &mut count, std::ptr::null_mut())
        } != 0).then_some(count)
    }
    fn wait_disconnect(file: &File, limit: Duration) {
        let deadline = Instant::now() + limit;
        while available(file).is_some() {
            assert!(Instant::now() < deadline, "inert terminal never retired");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn exact_terminal_receipt_reports_a_match_not_expiry() {
        const ID: &str = "3ab46879-3f92-4f13-8d34-0ed851c644ad";
        let name = native_pipe_name().unwrap();
        let server = open_effect_listener(&name).unwrap();
        let mut peer = OpenOptions::new().read(true).write(true).open(name).unwrap();
        let handle = server.as_raw_handle();
        // SAFETY: the exact client connected before this server call.
        assert!(unsafe { ConnectNamedPipe(handle, std::ptr::null_mut()) != 0
            || GetLastError() == ERROR_PIPE_CONNECTED });
        let worker = thread::spawn(move || {
            let mut reader = BufReader::new(server);
            let mut exchange = Exchange { pipe: &mut reader, request_id: ID };
            exchange.wait_for_terminal_delivery(&|| true)
        });
        writeln!(peer, "{{\"phase\":\"received\",\"requestId\":\"{ID}\"}}").unwrap();
        assert!(worker.join().unwrap(), "matching receipt cannot be reported as timeout");
    }

    #[test]
    fn inert_terminal_survives_slow_reader_and_wait_is_bounded() {
        const ID: &str = "3ab46879-3f92-4f13-8d34-0ed851c644ad";
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let source = ConfigLocation::from_parts(root.clone(), root.clone(),
            Some(root.join("missing.json").into_os_string()), None).unwrap();
        let mut pipe = ChildEffectPipe::start(source).unwrap();
        pipe.bind_child(std::process::id());

        fn inert_request(pipe: &ChildEffectPipe) -> BufReader<File> {
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut peer = loop {
                if let Ok(file) = OpenOptions::new().read(true).write(true).open(pipe.name()) {
                    break file;
                }
                assert!(Instant::now() < deadline, "inert pipe did not accept the next request");
                thread::sleep(Duration::from_millis(5));
            };
            // Missing primary config and missing clipboard text: neither
            // path can enter the clipboard body, even in an interactive run.
            writeln!(peer, "{}", json!({"version":1,"requestId":ID,"workspace":"repo",
                "action":"clipboard_write","arguments":{"action":"clipboard_write"}})).unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                match available(&peer) {
                    Some(0) => (),
                    Some(_) => break,
                    None => panic!("inert terminal disconnected before it could be read"),
                }
                assert!(Instant::now() < deadline, "inert terminal produced no bytes");
                thread::sleep(Duration::from_millis(5));
            }
            // Leave the terminal queued; the old immediate disconnect
            // discards it even though its write returned successfully.
            thread::sleep(Duration::from_millis(100));
            let mut peer = BufReader::new(peer);
            let mut line = String::new();
            peer.read_line(&mut line).unwrap();
            assert_eq!(serde_json::from_str::<Value>(&line).unwrap(),
                json!({"phase":"result","requestId":ID,"ok":false,"error":UNAVAILABLE}));
            peer
        }
        let ack = format!("{{\"phase\":\"received\",\"requestId\":\"{ID}\"}}\n");
        let mut peer = inert_request(&pipe);
        peer.get_mut().write_all(&ack.as_bytes()[..1]).unwrap();
        thread::sleep(Duration::from_millis(50));
        assert_eq!(available(peer.get_ref()), Some(0), "partial receipt consumed the pipe early");
        peer.get_mut().write_all(&ack.as_bytes()[1..]).unwrap();
        wait_disconnect(peer.get_ref(), Duration::from_secs(3));
        drop(peer);

        let mut peer = inert_request(&pipe);
        peer.get_mut().write_all(b"{").unwrap(); // no terminating newline
        wait_disconnect(peer.get_ref(), Duration::from_secs(3));
        drop(peer);

        let mut peer = inert_request(&pipe);
        peer.get_mut().write_all(&[b'x'; REPLY_LIMIT as usize + 1]).unwrap();
        wait_disconnect(peer.get_ref(), Duration::from_secs(3));
        drop(peer);

        let peer = inert_request(&pipe);
        drop(peer); // client disappears while waiting for a receipt
        let peer = inert_request(&pipe);
        assert!(pipe.stop(), "terminal receipt waiting blocked stop");
        drop(peer);
    }

    // Isolated hosted Windows runner only: exercises actual owner policy,
    // pipe attestation, per-effect acknowledgements and native clipboard.
    // Never run on a developer or customer desktop.
    #[test]
    #[ignore = "changes only the disposable hosted Windows CI clipboard"]
    fn authorized_pipe_rechecks_and_roundtrips_native_clipboard() {
        use std::{fs, io::{BufRead as _, Write as _}};
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let directory = root.join(".rel-ai-mcp");
        fs::create_dir(&directory).unwrap();
        fs::write(
            directory.join("config.json"),
            serde_json::to_vec(&json!({
                "version":7,
                "workspaces":{"repo":{"path":root}},
                "computerControl":{"enabled":true}
            })).unwrap()
        ).unwrap();
        let source = ConfigLocation::from_parts(root.clone(), root.clone(), None, None).unwrap();
        source.with_verified_computer_control("repo", |verify| {
            verify().expect("the private positive owner must stay live");
        }).expect("the temporary native owner config must be admitted");

        let mut pipe = ChildEffectPipe::start(source).unwrap();
        // A native test process deliberately occupies both ends; only the
        // private listener's kernel PID check permits this fixture.
        pipe.bind_child(std::process::id());
        fn request(pipe: &ChildEffectPipe, action: &str, text: Option<&str>) -> Value {
            let id = "3ab46879-3f92-4f13-8d34-0ed851c644ad";
            let file = OpenOptions::new().read(true).write(true).open(pipe.name()).unwrap();
            let mut client = BufReader::new(file);
            let mut args = json!({"action":action});
            if let Some(text) = text { args["text"] = json!(text); }
            let frame = json!({
                "version":1, "requestId":id, "workspace":"repo",
                "action":action, "arguments":args, "timeoutMs":8_000,
            });
            writeln!(client.get_mut(), "{}", frame).unwrap();
            client.get_mut().flush().unwrap();
            let mut saw_started = false;
            let mut rechecks = 0;
            loop {
                let mut line = String::new();
                assert_ne!(client.read_line(&mut line).unwrap(), 0, "native pipe disconnected without result");
                let msg: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(msg["requestId"], id);
                match msg["phase"].as_str().unwrap() {
                    "recheck" | "started" => {
                        if msg["phase"] == "started" {
                            assert!(!saw_started, "effect lease must be single-use");
                            saw_started = true;
                        } else { rechecks += 1; }
                        writeln!(client.get_mut(), "{}", json!({
                            "phase":msg["phase"],"requestId":id,"ok":true
                        })).unwrap();
                        client.get_mut().flush().unwrap();
                    }
                    "result" => {
                        writeln!(client.get_mut(), "{{\"phase\":\"received\",\"requestId\":\"{id}\"}}").unwrap();
                        wait_disconnect(client.get_ref(), Duration::from_secs(3));
                        assert_eq!(msg["ok"], true, "the retained native owner must succeed; result code: {:?}", msg["error"]);
                        assert!(saw_started);
                        assert!(rechecks >= 2, "every effect must recheck the live owner");
                        return msg["result"].clone();
                    }
                    other => panic!("unexpected native owner phase {other}"),
                }
            }
        }
        struct Clear<'a>(&'a ChildEffectPipe);
        impl Drop for Clear<'_> {
            fn drop(&mut self) { let _ = request(self.0, "clipboard_write", Some("")); }
        }
        let _clear = Clear(&pipe);
        let expected = "Rust native pipe clipboard";
        assert_eq!(request(&pipe, "clipboard_write", Some(expected))["ok"], true);
        let read = request(&pipe, "clipboard_read", None);
        assert_eq!(read["text"], expected);
        drop(_clear);
        assert!(pipe.stop());
    }

    #[test]
    fn raw_request_cannot_select_an_action_owner_by_json_flag() {
        let attack = json!({"version":1,"requestId":"a","workspace":"repo",
            "action":"click","arguments":{},"approved":true});
        assert!(serde_json::from_value::<NativeRequest>(attack).is_err());
    }
}
