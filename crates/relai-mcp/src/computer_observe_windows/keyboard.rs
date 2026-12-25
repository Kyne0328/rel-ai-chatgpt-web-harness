//! Native keyboard input bound to one authorized, retained Windows window.
//! No focus stealing, clipboard fallback, arbitrary HWND, or hidden retry.
use super::{OwnedTarget, WindowIdentity, before_deadline, window_pid};
use serde_json::{Value, json};
use std::{mem::size_of, time::{Duration, Instant}};
use windows::Win32::UI::{
    Input::KeyboardAndMouse::{
        GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
        KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LBUTTON,
        VK_LWIN, VK_MBUTTON, VK_MENU, VK_RBUTTON, VK_RWIN, VK_SHIFT, VK_XBUTTON1, VK_XBUTTON2,
    },
    WindowsAndMessaging::{GA_ROOT, GetAncestor, GetForegroundWindow, GetGUIThreadInfo, GUITHREADINFO},
};
const INVALID: &str = "INVALID_TOOL_ARGUMENTS";
const UNVERIFIED: &str = "COMPUTER_INPUT_TARGET_UNVERIFIED";
const UNKNOWN: &str = "COMPUTER_INPUT_OUTCOME_UNKNOWN";
const LIMIT: usize = 64 * 1024;
type Check<'a> = &'a mut dyn FnMut() -> Result<(), &'static str>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stroke { vk: u16, scan: u16, unicode: bool, release: bool }
impl Stroke {
    fn key(vk: u16, release: bool) -> Self { Self { vk, scan:0, unicode:false, release } }
    fn text(scan: u16, release: bool) -> Self { Self { vk:0, scan, unicode:true, release } }
    fn native(self) -> INPUT {
        let mut dw_flags = if self.unicode { KEYEVENTF_UNICODE } else { KEYBD_EVENT_FLAGS(0) };
        if self.release { dw_flags |= KEYEVENTF_KEYUP; }
        INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT {
            wVk: VIRTUAL_KEY(self.vk), wScan:self.scan, dwFlags:dw_flags, time:0, dwExtraInfo:0,
        } } }
    }
}
struct Plan { events: Vec<Stroke>, result: Value }

fn key_name(raw: &str) -> Option<(String,u16)> {
    let name = raw.trim().to_ascii_lowercase();
    let value = match name.as_str() {
        "return" => "enter", "esc" => "escape", "spacebar" => "space",
        "del" => "delete", "arrowup" => "up", "arrowdown" => "down",
        "arrowleft" => "left", "arrowright" => "right", _ => &name,
    };
    let key = match value {
        "enter" => 0x0d, "escape" => 0x1b, "space" => 0x20, "tab" => 0x09,
        "backspace" => 0x08, "delete" => 0x2e, "insert" => 0x2d,
        "home" => 0x24, "end" => 0x23, "pageup" => 0x21, "pagedown" => 0x22,
        "left" => 0x25, "up" => 0x26, "right" => 0x27, "down" => 0x28,
        "capslock" => 0x14, "numlock" => 0x90, "scrolllock" => 0x91,
        "pause" => 0x13, "printscreen" => 0x2c,
        "-" => 0xbd, "=" => 0xbb, "[" => 0xdb, "]" => 0xdd,
        ";" => 0xba, "'" => 0xde, "," => 0xbc, "." => 0xbe,
        "/" => 0xbf, "\\" => 0xdc,
        _ if value.len() == 1 => {
            let c = value.as_bytes()[0];
            if c.is_ascii_lowercase() { u16::from(c.to_ascii_uppercase()) }
            else if c.is_ascii_digit() { u16::from(c) }
            else { return None; }
        }
        _ if value.starts_with('f') => {
            let n = value[1..].parse::<u16>().ok()?;
            if !(1..=24).contains(&n) { return None; }
            0x6f + n
        }
        _ => return None,
    };
    Some((value.to_owned(),key))
}
fn modifier(raw: &str) -> Option<(&'static str, u16)> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "ctrl"|"control" => Some(("control",VK_CONTROL.0)),
        "shift" => Some(("shift",VK_SHIFT.0)),
        "alt"|"option" => Some(("alt",VK_MENU.0)),
        "cmd"|"command"|"meta"|"win"|"super" => Some(("command",VK_LWIN.0)),
        _ => None,
    }
}
fn plan(action: &str, args: &Value) -> Result<Plan, &'static str> {
    let obj = args.as_object().ok_or(INVALID)?;
    match action {
        "type" => {
            let text = obj.get("text").and_then(Value::as_str).ok_or(INVALID)?;
            if text.is_empty() || text.len() > LIMIT { return Err(INVALID); }
            let mut events = Vec::with_capacity(text.encode_utf16().count()*2);
            for u in text.encode_utf16() {
                events.extend([Stroke::text(u,false),Stroke::text(u,true)]);
            }
            Ok(Plan { result:json!({"executed":true,"textLength":events.len()/2}),events })
        }
        "key" => {
            let text = obj.get("key").and_then(Value::as_str).ok_or(INVALID)?;
            if modifier(text).is_some() { return Err(INVALID); }
            let (key,vk) = key_name(text).ok_or(INVALID)?;
            Ok(Plan { result:json!({"executed":true,"key":key}),
                events:vec![Stroke::key(vk,false),Stroke::key(vk,true)] })
        }
        "hotkey" => {
            let keys = obj.get("keys").and_then(Value::as_array).ok_or(INVALID)?;
            if !(2..=32).contains(&keys.len()) { return Err(INVALID); }
            let names = keys.iter().map(Value::as_str).collect::<Option<Vec<_>>>().ok_or(INVALID)?;
            if modifier(names[names.len()-1]).is_some() { return Err(INVALID); }
            let (key,vk) = key_name(names[names.len()-1]).ok_or(INVALID)?;
            let mut canonical = Vec::with_capacity(names.len());
            let mut held = Vec::new();
            for &raw in &names[..names.len()-1] {
                let (name,code) = modifier(raw).ok_or(INVALID)?;
                canonical.push(name);
                if !held.contains(&code) { held.push(code); }
            }
            canonical.push(&key);
            let mut events:Vec<Stroke> = held.iter().map(|&k| Stroke::key(k,false)).collect();
            events.extend([Stroke::key(vk,false), Stroke::key(vk,true)]);
            events.extend(held.iter().rev().map(|&k| Stroke::key(k,true)));
            Ok(Plan { result:json!({"executed":true,"key":key,"keys":canonical}),events })
        }
        _ => Err(INVALID),
    }
}
fn focus(target: &OwnedTarget<'_>) -> Result<(), &'static str> {
    target.verify()?;
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.0.is_null() || unsafe { GetAncestor(foreground,GA_ROOT) } != target.hwnd {
        return Err(UNVERIFIED);
    }
    let mut gui = GUITHREADINFO { cbSize:size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    // Read-only checks: never activate a window or redirect input.
    unsafe { GetGUIThreadInfo(0,&mut gui) }.map_err(|_| UNVERIFIED)?;
    let focus = gui.hwndFocus;
    if focus.0.is_null() || !gui.hwndCapture.0.is_null()
        || !gui.hwndMenuOwner.0.is_null() || !gui.hwndMoveSize.0.is_null()
        || unsafe { GetAncestor(focus,GA_ROOT) } != target.hwnd {
        return Err(UNVERIFIED);
    }
    let pid = window_pid(focus)?;
    if pid != target.expected.process.process_id
        && !target.expected.content.as_deref().is_some_and(|child| child.process.process_id == pid) {
        return Err(UNVERIFIED);
    }
    if [VK_LBUTTON,VK_RBUTTON,VK_MBUTTON,VK_XBUTTON1,VK_XBUTTON2,
        VK_CONTROL,VK_MENU,VK_SHIFT,VK_LWIN,VK_RWIN]
        .iter().any(|vk| unsafe { GetAsyncKeyState(i32::from(vk.0)) } < 0) {
        return Err(UNVERIFIED);
    }
    target.verify()
}
/// The authenticated caller retains the exact owner request and supplies its
/// live lease/cancellation callbacks. Public arguments cannot select the HWND.
#[allow(clippy::too_many_arguments)]
pub(crate) fn execute(
    app:&str, identity:&WindowIdentity, action:&str, args:&Value,
    deadline:Instant, canceled:impl Fn()->bool,
    before_effect:Check<'_>, recheck:Check<'_>,
) -> Result<Value,&'static str> {
    if app.trim().is_empty() || app.encode_utf16().count()>240
        || app.chars().any(char::is_control) { return Err(INVALID); }
    let prepared = plan(action,args)?;
    let deadline = deadline.min(Instant::now()+Duration::from_secs(8));
    let target = OwnedTarget::open(identity)?;
    let mut guard = || {
        recheck()?;
        before_deadline(deadline,&canceled)?;
        focus(&target)
    };
    guard()?;
    before_effect()?;
    guard().map_err(|_| UNKNOWN)?;
    for chunk in prepared.events.chunks(64) {
        guard().map_err(|_| UNKNOWN)?;
        let packets:Vec<INPUT> = chunk.iter().copied().map(Stroke::native).collect();
        // Key and hotkey press/release are one SendInput call, never split.
        // Text chunks end on whole UTF-16 key press/release pairs.
        if unsafe { SendInput(&packets,size_of::<INPUT>() as i32) } != packets.len() as u32 {
            return Err(UNKNOWN);
        }
    }
    guard().map_err(|_| UNKNOWN)?;
    Ok(prepared.result)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn utf16_type_pairs_and_bound() {
        let p = plan("type",&json!({"text":"A🦀\n"})).unwrap();
        assert_eq!(p.result["textLength"],4);
        assert_eq!(p.events.len(),8);
        assert_eq!(p.events[0],Stroke::text(65,false));
        assert_eq!(p.events[1],Stroke::text(65,true));
        assert_eq!(p.events[2].scan,0xd83e);
        assert_eq!(p.events[4].scan,0xdd80);
        assert!(plan("type",&json!({"text":""})).is_err());
        assert!(plan("type",&json!({"text":"a".repeat(LIMIT+1)})).is_err());
    }
    #[test]
    fn canonical_keys_and_invalid_input() {
        assert_eq!(plan("key",&json!({"key":"ArrowLeft"})).unwrap().result["key"],"left");
        assert_eq!(plan("key",&json!({"key":"F24"})).unwrap().events[0].vk,0x87);
        for bad in ["control","unknown","f25",""] {
            assert!(plan("key",&json!({"key":bad})).is_err());
        }
        let p = plan("hotkey",&json!({"keys":["CTRL","control","Shift","c"]})).unwrap();
        assert_eq!(p.result["keys"],json!(["control","control","shift","c"]));
        assert_eq!(p.events,vec![
            Stroke::key(VK_CONTROL.0,false),Stroke::key(VK_SHIFT.0,false),
            Stroke::key(0x43,false),Stroke::key(0x43,true),
            Stroke::key(VK_SHIFT.0,true),Stroke::key(VK_CONTROL.0,true)]);
        assert!(plan("hotkey",&json!({"keys":["ctrl"]})).is_err());
        assert!(plan("hotkey",&json!({"keys":["ctrl","other","a"]})).is_err());
    }
}
