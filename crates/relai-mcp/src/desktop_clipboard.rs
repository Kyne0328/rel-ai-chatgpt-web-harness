//! Windows text clipboard for the authenticated, app-owned desktop operation.
//! No CLI, renderer IPC, caller-supplied HWND, clipboard monitoring, or logging.
//! The receiver owns the request lease, deadline and worker lifetime. In
//! particular, GetClipboardData can wait on an external delayed renderer.
use serde_json::{Map, Value, json};
use zeroize::Zeroizing;

const LIMIT: usize = 64 * 1024;
const TOO_LARGE: &str = "Clipboard text exceeds the 64 KiB safety limit.";
const UNAVAILABLE: &str = "CLIPBOARD_UNAVAILABLE";
const WRITE_UNKNOWN: &str = "CLIPBOARD_WRITE_OUTCOME_UNKNOWN";
type Check<'a> = &'a mut dyn FnMut() -> Result<(), &'static str>;

#[cfg(windows)]
pub(crate) fn call(
    args: &Map<String, Value>,
    before_effect: Check<'_>,
    recheck: Check<'_>,
) -> Result<Value, &'static str> {
    run(args, before_effect, recheck, &mut win32::Native::default())
}

#[derive(Clone, Copy, PartialEq)]
enum Format {
    Unicode,
    Ascii,
}

// Only the Windows implementation can obtain clipboard handles. The test
// implementation supplies inert values and records the commit boundary.
trait Clipboard {
    fn prepare(&mut self, terminated: &[u16]) -> Result<(), &'static str>;
    fn open(&mut self, recheck: Check<'_>) -> Result<(), &'static str>;
    fn read(&mut self, format: Format) -> Result<Zeroizing<String>, &'static str>;
    fn empty(&mut self) -> bool;
    fn publish(&mut self) -> bool;
    fn close(&mut self) -> bool;
}

fn run(
    args: &Map<String, Value>,
    before_effect: Check<'_>,
    recheck: Check<'_>,
    clipboard: &mut impl Clipboard,
) -> Result<Value, &'static str> {
    let write = match args.get("action").and_then(Value::as_str) {
        Some("clipboard_read") if args.len() == 1 => None,
        Some("clipboard_write") if args.len() == 2 => {
            let text = args
                .get("text")
                .and_then(Value::as_str)
                .ok_or("Clipboard text must be a string.")?;
            // The public schema caps code points. Apply the byte limit after
            // NUL stripping, as in the installed desktop manager.
            if text.len() > 4 * LIMIT
                || text.chars().take(LIMIT + 1).count() > LIMIT
                || text.bytes().filter(|b| *b != 0).count() > LIMIT
            {
                return Err(TOO_LARGE);
            }
            Some(text)
        }
        _ => return Err("INVALID_TOOL_ARGUMENTS"),
    };
    recheck()?;
    // Allocate and unlock everything before EmptyClipboard. An empty string
    // clears the clipboard without advertising a new text format, like Chromium.
    let mut has_text = false;
    if let Some(text) = write {
        let mut units = Zeroizing::new(Vec::with_capacity(text.len().min(LIMIT) + 1));
        units.extend(text.encode_utf16().filter(|u| *u != 0));
        if !units.is_empty() {
            has_text = true;
            units.push(0);
            clipboard.prepare(&units)?;
        }
    }
    clipboard.open(recheck)?;
    // The request can have been cancelled while acquiring the Windows lock.
    // The single-use callback also validates the exact request before commit.
    if let Err(reason) = recheck().and_then(|_| before_effect()) {
        clipboard.close();
        return Err(reason);
    }
    if write.is_some() {
        // EmptyClipboard is itself a mutation. Never retry, cancel between
        // Empty and Set, or claim a clean refusal once this pair has started.
        let committed = clipboard.empty() && (!has_text || clipboard.publish());
        let closed = clipboard.close();
        if !committed || !closed {
            return Err(WRITE_UNKNOWN);
        }
        return Ok(json!({"ok":true,"platform":"win32"}));
    }
    let observed = clipboard.read(Format::Unicode).and_then(|text| {
        if text.is_empty() {
            // Electron's Windows readText also consults CF_TEXT if the Unicode
            // representation is empty. Keep both reads under the same lock.
            recheck()?;
            clipboard.read(Format::Ascii)
        } else {
            Ok(text)
        }
    });
    let closed = clipboard.close();
    recheck()?;
    if !closed {
        return Err(UNAVAILABLE);
    }
    let mut text = observed?;
    if text.len() > LIMIT {
        return Err(TOO_LARGE);
    }
    // Move the observation into the private reply only after re-admission.
    let mut result = json!({"ok":true,"platform":"win32"});
    result["text"] = Value::String(std::mem::take(&mut text));
    Ok(result)
}

// Read only through the terminator, not the rest of an overallocated HGLOBAL.
// One UTF-16 unit requires at least one UTF-8 byte on average, so at most
// LIMIT+1 units (including the terminator) need to be examined.
fn decode(
    count: usize,
    mut unit: impl FnMut(usize) -> u16,
) -> Result<Zeroizing<String>, &'static str> {
    let mut terminated = false;
    let units = (0..count.min(LIMIT + 1)).map(&mut unit).take_while(|&u| {
        terminated = u == 0;
        !terminated
    });
    let mut text = Zeroizing::new(String::with_capacity(LIMIT));
    for decoded in char::decode_utf16(units) {
        let ch = decoded.map_err(|_| UNAVAILABLE)?;
        if text.len() + ch.len_utf8() > LIMIT {
            return Err(TOO_LARGE);
        }
        text.push(ch);
    }
    if !terminated {
        return Err(if count > LIMIT {
            TOO_LARGE
        } else {
            UNAVAILABLE
        });
    }
    Ok(text)
}

#[cfg(windows)]
mod win32 {
    use super::*;
    use std::{mem::size_of_val, ptr, thread, time::Duration};
    use windows_sys::{
        Win32::{
            Foundation::{GetLastError, GlobalFree, HGLOBAL, HWND, SetLastError},
            System::{
                DataExchange::{
                    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable,
                    OpenClipboard, SetClipboardData,
                },
                Memory::{
                    GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
                },
            },
            UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE},
        },
        core::w,
    };
    use zeroize::Zeroize;

    // Standard, public Windows clipboard format numbers (winuser.h).
    const CF_TEXT: u32 = 1;
    const CF_UNICODETEXT: u32 = 13;

    #[derive(Default)]
    pub(super) struct Native {
        window: HWND,
        opened: bool,
        block: HGLOBAL,
        bytes: usize,
    }

    impl Drop for Native {
        fn drop(&mut self) {
            // SAFETY: These handles are local to this worker thread. On a
            // successful SetClipboardData the block has already been disowned.
            unsafe {
                if self.opened {
                    CloseClipboard();
                }
                if !self.block.is_null() {
                    let p = GlobalLock(self.block).cast::<u8>();
                    if !p.is_null() {
                        std::slice::from_raw_parts_mut(p, self.bytes).zeroize();
                        GlobalUnlock(self.block);
                    }
                    GlobalFree(self.block);
                }
                if !self.window.is_null() {
                    DestroyWindow(self.window);
                }
            }
        }
    }

    impl Clipboard for Native {
        fn prepare(&mut self, terminated: &[u16]) -> Result<(), &'static str> {
            self.bytes = size_of_val(terminated);
            // SAFETY: Zeroed moveable storage, exactly sized for the bounded
            // UTF-16 string with final NUL. No ownership transfer yet.
            unsafe {
                self.block = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, self.bytes);
                if self.block.is_null() {
                    return Err(UNAVAILABLE);
                }
                let p = GlobalLock(self.block).cast::<u16>();
                if p.is_null() {
                    return Err(UNAVAILABLE);
                }
                ptr::copy_nonoverlapping(terminated.as_ptr(), p, terminated.len());
                SetLastError(0);
                if GlobalUnlock(self.block) != 0 || GetLastError() != 0 {
                    return Err(UNAVAILABLE);
                }
            }
            Ok(())
        }

        fn open(&mut self, recheck: Check<'_>) -> Result<(), &'static str> {
            // SAFETY: A private message-only system-class window, never a
            // foreground window. EmptyClipboard with a NULL owner would make
            // SetClipboardData fail. Destroyed by this same thread on drop.
            self.window = unsafe {
                CreateWindowExW(
                    0,
                    w!("STATIC"),
                    ptr::null(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null(),
                )
            };
            if self.window.is_null() {
                return Err(UNAVAILABLE);
            }
            // Chromium's bounded contention policy, only before any effect.
            for attempt in 0..5 {
                if attempt != 0 {
                    thread::sleep(Duration::from_millis(5));
                }
                recheck()?;
                // SAFETY: the owner window remains live until after close.
                if unsafe { OpenClipboard(self.window) } != 0 {
                    self.opened = true;
                    return Ok(());
                }
            }
            Err(UNAVAILABLE)
        }

        fn read(&mut self, format: Format) -> Result<Zeroizing<String>, &'static str> {
            let kind = if format == Format::Unicode {
                CF_UNICODETEXT
            } else {
                CF_TEXT
            };
            // SAFETY: OpenClipboard remains held. The OS owns this block,
            // which is only borrowed under GlobalLock, unlocked before close,
            // and never written, freed or retained. Each load is bounded by
            // GlobalSize and decode stops at the first NUL.
            unsafe {
                if IsClipboardFormatAvailable(kind) == 0 {
                    return Ok(Zeroizing::new(String::new()));
                }
                let handle = GetClipboardData(kind);
                if handle.is_null() {
                    return Err(UNAVAILABLE);
                }
                let size = GlobalSize(handle);
                let p = GlobalLock(handle).cast::<u8>();
                if p.is_null() {
                    return Err(UNAVAILABLE);
                }
                let text = match format {
                    Format::Unicode => {
                        decode(size / 2, |i| p.cast::<u16>().add(i).read_unaligned())
                    }
                    Format::Ascii => decode(size, |i| u16::from(*p.add(i))),
                };
                SetLastError(0);
                if GlobalUnlock(handle) == 0 && GetLastError() != 0 {
                    return Err(UNAVAILABLE);
                }
                text
            }
        }

        fn empty(&mut self) -> bool {
            // SAFETY: Called once, inside the admitted open session.
            unsafe { EmptyClipboard() != 0 }
        }

        fn publish(&mut self) -> bool {
            // SAFETY: The private window now owns the clipboard. Only an
            // unlocked, moveable, NUL-terminated allocation is transferred.
            if self.block.is_null()
                || unsafe { SetClipboardData(CF_UNICODETEXT, self.block) }.is_null()
            {
                return false;
            }
            self.block = ptr::null_mut();
            true
        }

        fn close(&mut self) -> bool {
            // SAFETY: Same thread that successfully opened the clipboard.
            if unsafe { CloseClipboard() } == 0 {
                return false;
            }
            self.opened = false;
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[derive(Default)]
    struct Inert {
        unicode: Vec<u16>,
        ascii: Vec<u8>,
        prepared: Vec<u16>,
        events: Vec<&'static str>,
        fail_at: Option<&'static str>,
    }

    impl Inert {
        fn step(&mut self, step: &'static str) -> bool {
            self.events.push(step);
            self.fail_at != Some(step)
        }
    }

    impl Clipboard for Inert {
        fn prepare(&mut self, terminated: &[u16]) -> Result<(), &'static str> {
            self.prepared = terminated.to_vec();
            self.step("prepare").then_some(()).ok_or(UNAVAILABLE)
        }
        fn open(&mut self, recheck: Check<'_>) -> Result<(), &'static str> {
            recheck()?;
            self.step("open").then_some(()).ok_or(UNAVAILABLE)
        }
        fn read(&mut self, format: Format) -> Result<Zeroizing<String>, &'static str> {
            match format {
                Format::Unicode => {
                    self.step("unicode");
                    decode(self.unicode.len(), |i| self.unicode[i])
                }
                Format::Ascii => {
                    self.step("ascii");
                    decode(self.ascii.len(), |i| u16::from(self.ascii[i]))
                }
            }
        }
        fn empty(&mut self) -> bool {
            self.step("empty")
        }
        fn publish(&mut self) -> bool {
            self.step("publish")
        }
        fn close(&mut self) -> bool {
            self.step("close")
        }
    }
    fn write(text: &str) -> Value {
        json!({"action":"clipboard_write","text":text})
    }
    fn read() -> Value {
        json!({"action":"clipboard_read"})
    }

    fn exercise(cb: &mut Inert, args: Value) -> Result<Value, &'static str> {
        let mut starts = 0;
        let result = run(
            args.as_object().unwrap(),
            &mut || {
                starts += 1;
                Ok(())
            },
            &mut || Ok(()),
            cb,
        );
        assert_eq!(
            starts,
            usize::from(cb.events.iter().any(|x| matches!(*x, "unicode" | "empty")))
        );
        result
    }

    #[test]
    fn unicode_roundtrip_and_empty_clear() {
        let mut cb = Inert::default();
        assert_eq!(
            exercise(&mut cb, write("é\0📎\r\n")).unwrap(),
            json!({"ok":true,"platform":"win32"})
        );
        assert_eq!(cb.prepared, "é📎\r\n\0".encode_utf16().collect::<Vec<_>>());
        assert_eq!(cb.events, ["prepare", "open", "empty", "publish", "close"]);
        let mut cb = Inert {
            unicode: cb.prepared,
            ..Default::default()
        };
        cb.unicode.extend("never disclose this".encode_utf16());
        assert_eq!(
            exercise(&mut cb, read()).unwrap(),
            json!({"ok":true,"platform":"win32","text":"é📎\r\n"})
        );
        assert_eq!(cb.events, ["open", "unicode", "close"]);
        for value in ["", "\0\0"] {
            let mut cb = Inert::default();
            exercise(&mut cb, write(value)).unwrap();
            assert_eq!(cb.events, ["open", "empty", "close"]);
        }
    }

    #[test]
    fn empty_unicode_observes_only_the_ascii_text_format() {
        for input in ["", "legacy"] {
            let mut cb = Inert {
                unicode: vec![0],
                ascii: [input.as_bytes(), &[0]].concat(),
                ..Default::default()
            };
            assert_eq!(exercise(&mut cb, read()).unwrap()["text"], input);
            assert_eq!(cb.events, ["open", "unicode", "ascii", "close"]);
        }
    }

    #[test]
    fn limit_is_in_utf8_bytes_not_utf16_units() {
        for value in [
            "x".repeat(LIMIT),
            "é".repeat(LIMIT / 2),
            "📎".repeat(LIMIT / 4),
        ] {
            let mut cb = Inert::default();
            exercise(&mut cb, write(&value)).unwrap();
            let mut cb = Inert {
                unicode: cb.prepared,
                ..Default::default()
            };
            assert_eq!(exercise(&mut cb, read()).unwrap()["text"], value);
            let over = value + "x";
            let mut cb = Inert::default();
            assert_eq!(exercise(&mut cb, write(&over)).unwrap_err(), TOO_LARGE);
            assert!(cb.events.is_empty());
            cb.unicode = over.encode_utf16().chain([0]).collect();
            assert_eq!(exercise(&mut cb, read()).unwrap_err(), TOO_LARGE);
            assert_eq!(cb.events, ["open", "unicode", "close"]);
        }
    }

    #[test]
    fn malformed_or_overallocated_blocks_never_leak_tail_or_fall_back() {
        for units in [vec![97], vec![0xd800, 0], vec![0xdc00, 0]] {
            let mut cb = Inert {
                unicode: units,
                ..Default::default()
            };
            assert_eq!(exercise(&mut cb, read()).unwrap_err(), UNAVAILABLE);
            assert_eq!(cb.events, ["open", "unicode", "close"]);
        }
        let mut n = 0;
        assert_eq!(
            decode(usize::MAX, |_| {
                n += 1;
                97
            })
            .unwrap_err(),
            TOO_LARGE
        );
        assert_eq!(n, LIMIT + 1);
        assert_eq!(*decode(usize::MAX, |i| [97, 0][i]).unwrap(), "a");
    }

    #[test]
    fn deny_extra_authority_and_unsupported_requests_without_os_access() {
        for args in [
            json!({"action":"clipboard_read","workspace":"spoofed"}),
            json!({"action":"clipboard_write","text":"a","hwnd":12}),
            json!({"action":"clipboard_write","text":1}),
            json!({"action":"clipboard_write"}),
            json!({"action":"other"}),
        ] {
            let mut cb = Inert::default();
            assert!(exercise(&mut cb, args).is_err());
            assert!(cb.events.is_empty());
        }
    }

    #[test]
    fn rejected_lease_releases_lock_without_observing_or_mutating() {
        for args in [read(), write("sensitive")] {
            let mut cb = Inert::default();
            let result = run(
                args.as_object().unwrap(),
                &mut || Err("REVOKED"),
                &mut || Ok(()),
                &mut cb,
            );
            assert_eq!(result.unwrap_err(), "REVOKED");
            assert!(cb.events.ends_with(&["open", "close"]));
            let mut cb = Inert::default();
            let result = run(
                args.as_object().unwrap(),
                &mut || panic!(),
                &mut || Err("CANCELLED"),
                &mut cb,
            );
            assert_eq!(result.unwrap_err(), "CANCELLED");
            assert!(cb.events.is_empty());
        }
    }

    #[test]
    fn cancellation_after_effect_suppresses_read_not_committed_write() {
        for args in [read(), write("sensitive")] {
            let mut cb = Inert {
                unicode: "secret\0".encode_utf16().collect(),
                ..Default::default()
            };
            let started = Cell::new(false);
            let result = run(
                args.as_object().unwrap(),
                &mut || {
                    assert!(!started.replace(true));
                    Ok(())
                },
                &mut || {
                    if started.get() {
                        Err("CANCELLED")
                    } else {
                        Ok(())
                    }
                },
                &mut cb,
            );
            assert!(started.get());
            assert_eq!(cb.events.last(), Some(&"close"));
            if args == read() {
                assert_eq!(result.unwrap_err(), "CANCELLED");
            } else {
                assert_eq!(result.unwrap(), json!({"ok":true,"platform":"win32"}));
            }
        }
    }

    // This is intentionally opt-in: it changes only the disposable runner's
    // process clipboard, never a developer's or customer's desktop.
    #[cfg(windows)]
    #[test]
    #[ignore = "requires the disposable interactive Windows CI desktop"]
    fn native_windows_clipboard_roundtrip_and_denied_write() {
        struct ClearClipboard;
        impl Drop for ClearClipboard {
            fn drop(&mut self) {
                let args = write("");
                let _ = call(args.as_object().unwrap(), &mut || Ok(()), &mut || Ok(()));
            }
        }
        let _clear = ClearClipboard;
        let write_args = write("Rust\0 clipboard 📎\r\n");
        assert_eq!(
            call(write_args.as_object().unwrap(), &mut || Ok(()), &mut || Ok(())),
            Ok(json!({"ok":true,"platform":"win32"}))
        );
        let read_args = read();
        let observe = || call(read_args.as_object().unwrap(), &mut || Ok(()), &mut || Ok(()));
        assert_eq!(observe().unwrap()["text"], "Rust clipboard 📎\r\n");
        let denied = write("must not be published");
        assert_eq!(
            call(denied.as_object().unwrap(), &mut || Err("REVOKED"), &mut || Ok(())),
            Err("REVOKED")
        );
        assert_eq!(observe().unwrap()["text"], "Rust clipboard 📎\r\n");
    }

    #[test]
    fn outcome_after_clear_is_never_reported_as_safely_retryable() {
        for fail_at in ["prepare", "open", "empty", "publish", "close"] {
            let mut cb = Inert {
                fail_at: Some(fail_at),
                ..Default::default()
            };
            let error = exercise(&mut cb, write("sensitive")).unwrap_err();
            let mutated = !matches!(fail_at, "prepare" | "open");
            assert_eq!(error, if mutated { WRITE_UNKNOWN } else { UNAVAILABLE });
            assert_eq!(
                cb.events.iter().filter(|e| **e == "empty").count(),
                usize::from(mutated)
            );
            assert_eq!(
                cb.events.iter().filter(|e| **e == "publish").count(),
                usize::from(matches!(fail_at, "publish" | "close"))
            );
        }
    }
}
