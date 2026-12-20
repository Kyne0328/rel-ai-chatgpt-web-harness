//! The installed Displays turn reads the same startup X11 session as
//! xrandr --current. It does not enumerate another desktop, take pixels,
//! mutate outputs, or create a second process outside the Go/stop lease.
use super::ActionResult;
use serde_json::{Value, json};
use std::{
    env,
    ffi::{CString, c_char, c_int, c_ulong, c_ushort, c_void},
    os::unix::ffi::OsStrExt,
    ptr::NonNull,
    slice,
};

const FAIL: &str = "NATIVE_COMPUTER_DISPLAYS_UNAVAILABLE";
const MAX_NAMES: usize = 1024 * 1024;
const MAX_OUTPUTS: c_int = u16::MAX as c_int;
const CONNECTION_CONNECTED: c_ushort = 0;

type Display = c_void;
type Xid = c_ulong;

// Only the accessed prefixes of the public Xrandr.h C structures. They
// remain borrowed from libXrandr until the corresponding XRRFree* call.
#[repr(C)]
struct ScreenResources {
    timestamp: c_ulong,
    config_timestamp: c_ulong,
    ncrtc: c_int,
    crtcs: *const Xid,
    noutput: c_int,
    outputs: *const Xid,
}
#[repr(C)]
struct OutputInfo {
    timestamp: c_ulong,
    crtc: Xid,
    name: *const c_char,
    name_len: c_int,
    mm_width: c_ulong,
    mm_height: c_ulong,
    connection: c_ushort,
}
#[repr(C)]
struct CrtcInfo {
    timestamp: c_ulong,
    x: c_int,
    y: c_int,
    width: u32,
    height: u32,
    mode: Xid,
}

struct Library(*mut c_void);
impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: this is the one retained dlopen reference.
        unsafe { libc::dlclose(self.0) };
    }
}

struct Owned<T> {
    ptr: NonNull<T>,
    free: unsafe extern "C" fn(*mut T),
}
impl<T> Owned<T> {
    fn new(ptr: *mut T, free: unsafe extern "C" fn(*mut T)) -> Option<Self> {
        Some(Self { ptr: NonNull::new(ptr)?, free })
    }
}
impl<T> Drop for Owned<T> {
    fn drop(&mut self) {
        // SAFETY: each owning Query call releases exactly once on this thread.
        unsafe { (self.free)(self.ptr.as_ptr()) };
    }
}

fn projected_row(name: &[u8], primary: bool) -> Option<Value> {
    // Standard output names are one token. Match the previous xrandr
    // projection's first space-delimited field and UTF-8 replacement.
    let name = name.split(|byte| *byte == b'\0').next()?;
    let short = name.split(|byte| *byte == b' ').next()?;
    if short.is_empty() || short.iter().any(|byte| byte.is_ascii_control()) {
        return None;
    }
    let id = String::from_utf8_lossy(short);
    Some(json!({
        "id":id,"name":id,
        "primary":primary && short.len() == name.len(),
        "coordinateSpace":"display-local-pixels"
    }))
}

fn rows() -> Result<Vec<Value>, &'static str> {
    let display_name = env::var_os("DISPLAY").ok_or(FAIL)?;
    if display_name.to_string_lossy().trim().is_empty() {
        return Err(FAIL);
    }
    let display_name = CString::new(display_name.as_bytes()).map_err(|_| FAIL)?;
    // SAFETY: names and exact signatures come from Xlib.h and Xrandr.h.
    // This loader uses the installed system libXrandr, with libX11 as its
    // dependency. The canonical child is not given a library search override
    // or any request-derived display environment.
    unsafe {
        let handle = libc::dlopen(c"libXrandr.so.2".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
        if handle.is_null() {
            return Err(FAIL);
        }
        let library = Library(handle);
        macro_rules! symbol {
            ($name:literal, $signature:ty) => {{
                let pointer = libc::dlsym(library.0, concat!($name, "\0").as_ptr().cast());
                if pointer.is_null() {
                    return Err(FAIL);
                }
                std::mem::transmute::<*mut c_void, $signature>(pointer)
            }};
        }
        let open = symbol!("XOpenDisplay", unsafe extern "C" fn(*const c_char) -> *mut Display);
        let close = symbol!("XCloseDisplay", unsafe extern "C" fn(*mut Display) -> c_int);
        let root_window = symbol!("XDefaultRootWindow", unsafe extern "C" fn(*mut Display) -> Xid);
        let version = symbol!("XRRQueryVersion", unsafe extern "C" fn(*mut Display, *mut c_int, *mut c_int) -> c_int);
        let resources = symbol!("XRRGetScreenResourcesCurrent", unsafe extern "C" fn(*mut Display, Xid) -> *mut ScreenResources);
        let free_resources = symbol!("XRRFreeScreenResources", unsafe extern "C" fn(*mut ScreenResources));
        let output = symbol!("XRRGetOutputInfo", unsafe extern "C" fn(*mut Display, *mut ScreenResources, Xid) -> *mut OutputInfo);
        let free_output = symbol!("XRRFreeOutputInfo", unsafe extern "C" fn(*mut OutputInfo));
        let crtc = symbol!("XRRGetCrtcInfo", unsafe extern "C" fn(*mut Display, *mut ScreenResources, Xid) -> *mut CrtcInfo);
        let free_crtc = symbol!("XRRFreeCrtcInfo", unsafe extern "C" fn(*mut CrtcInfo));
        let primary = symbol!("XRRGetOutputPrimary", unsafe extern "C" fn(*mut Display, Xid) -> Xid);
        // Keep Xlib cleanup in this action process, including ordinary early
        // errors. V2 cancel/deadline kills and reaps this process itself, so
        // there is no X11 command or worker left after the queue turn.
        struct Connection(NonNull<Display>, unsafe extern "C" fn(*mut Display) -> c_int);
        impl Drop for Connection {
            fn drop(&mut self) {
                // SAFETY: this instance owns the one successful XOpenDisplay.
                unsafe { (self.1)(self.0.as_ptr()) };
            }
        }
        let connection = Connection(NonNull::new(open(display_name.as_ptr())).ok_or(FAIL)?, close);
        let display = connection.0.as_ptr();
        let (mut major, mut minor) = (0, 0);
        if version(display, &mut major, &mut minor) == 0 || major <= 0 || minor < 0 {
            return Err(FAIL);
        }
        // Old RandR 1.1 xrandr query only reports legacy screen modes and
        // therefore projects no active named outputs.
        if (major, minor) < (1, 2) {
            return Ok(Vec::new());
        }
        let root = root_window(display);
        let screen = Owned::new(resources(display, root), free_resources).ok_or(FAIL)?;
        let screen_ptr = screen.ptr.as_ptr();
        let count = (*screen_ptr).noutput;
        if !(0..=MAX_OUTPUTS).contains(&count) {
            return Err(FAIL);
        }
        if count == 0 {
            return Ok(Vec::new());
        }
        let outputs = NonNull::new((*screen_ptr).outputs.cast_mut()).ok_or(FAIL)?;
        let primary = if (major, minor) >= (1, 3) { primary(display, root) } else { 0 };
        let mut used = 0_usize;
        let mut rows = Vec::new();
        for &id in slice::from_raw_parts(outputs.as_ptr(), count as usize) {
            let entry = Owned::new(output(display, screen_ptr, id), free_output).ok_or(FAIL)?;
            let info = entry.ptr.as_ref();
            if info.connection != CONNECTION_CONNECTED || info.crtc == 0 {
                continue;
            }
            let active = Owned::new(crtc(display, screen_ptr, info.crtc), free_crtc).ok_or(FAIL)?;
            if active.ptr.as_ref().mode == 0 {
                continue;
            }
            let name_len = usize::try_from(info.name_len).map_err(|_| FAIL)?;
            used = used.checked_add(name_len + 1).filter(|n| *n <= MAX_NAMES).ok_or(FAIL)?;
            if name_len == 0 {
                continue;
            }
            let name = NonNull::new(info.name.cast_mut()).ok_or(FAIL)?;
            let name = slice::from_raw_parts(name.as_ptr().cast::<u8>(), name_len);
            if let Some(row) = projected_row(name, id == primary) {
                rows.push(row);
            }
        }
        Ok(rows)
    }
}

pub(super) fn run(alias: &str) -> ActionResult {
    let rows = rows()?;
    Ok(json!({
        "ok":true, "workspace":alias, "action":"displays", "platform":"linux",
        "engine":"@midscene/computer", "count":rows.len(), "displays":rows
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xrandr_names_project_only_the_existing_metadata_shape() {
        assert_eq!(projected_row(b"screen-1", true), Some(json!({
            "id":"screen-1","name":"screen-1","primary":true,"coordinateSpace":"display-local-pixels"
        })));
        assert_eq!(projected_row(b"DP-1 Extra", true).unwrap()["primary"], false);
        assert!(projected_row(b"", false).is_none());
        assert!(projected_row(b"DP-1\nOther", false).is_none());
    }
}
