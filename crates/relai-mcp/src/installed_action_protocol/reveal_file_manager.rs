//! One desktop request per authorized Reveal. Prefer the XDG portal for the
//! pinned item; only select FileManager1 if the portal is not available.
//! A sent request is never retried, including on cancellation or timeout.
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    os::{
        fd::{AsRawFd, BorrowedFd},
        unix::ffi::OsStrExt,
    },
    path::Path,
    ptr::null_mut,
    sync::{
        OnceLock,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

type Obj = *mut c_void;
type Bus = unsafe extern "C" fn(c_int, Obj, *mut Obj) -> Obj;
type Call = unsafe extern "C" fn(
    Obj,
    *const c_char,
    *const c_char,
    *const c_char,
    *const c_char,
    Obj,
    Obj,
    c_int,
    c_int,
    Obj,
    *mut Obj,
) -> Obj;
type Char = *const c_char;
type Signal = unsafe extern "C" fn(Obj, Char, Char, Char, Char, Obj, Obj);
type DropObj = unsafe extern "C" fn(Obj);
struct Gio {
    bus: Bus,
    remote_error: unsafe extern "C" fn(Obj) -> *mut c_char,
    free_error: DropObj,
    call: Call,
    call_fd: unsafe extern "C" fn(
        Obj,
        Char,
        Char,
        Char,
        Char,
        Obj,
        Obj,
        c_int,
        c_int,
        Obj,
        *mut Obj,
        Obj,
        *mut Obj,
    ) -> Obj,
    unique_name: unsafe extern "C" fn(Obj) -> Char,
    subscribe:
        unsafe extern "C" fn(Obj, Char, Char, Char, Char, Char, c_int, Signal, Obj, DropObj) -> u32,
    unsubscribe: unsafe extern "C" fn(Obj, u32),
    iterate: unsafe extern "C" fn(Obj, c_int) -> c_int,
    fd_list: unsafe extern "C" fn() -> Obj,
    append_fd: unsafe extern "C" fn(Obj, c_int, *mut Obj) -> c_int,
    new_handle: unsafe extern "C" fn(c_int) -> Obj,
    new_variant: unsafe extern "C" fn(Obj) -> Obj,
    new_entry: unsafe extern "C" fn(Obj, Obj) -> Obj,
    new_array: unsafe extern "C" fn(Char, *const Obj, usize) -> Obj,
    child: unsafe extern "C" fn(Obj, usize) -> Obj,
    new_uint: unsafe extern "C" fn(u32) -> Obj,
    uint_value: unsafe extern "C" fn(Obj) -> u32,
    text: unsafe extern "C" fn(Obj, *mut usize) -> Char,
    filename_to_uri: unsafe extern "C" fn(*const c_char, *const c_char, *mut Obj) -> *mut c_char,
    strings: unsafe extern "C" fn(*const *const c_char, isize) -> Obj,
    string: unsafe extern "C" fn(*const c_char) -> Obj,
    tuple: unsafe extern "C" fn(*const Obj, usize) -> Obj,
    variant_type: unsafe extern "C" fn(Obj) -> *const c_char,
    unref_variant: DropObj,
    unref_object: DropObj,
    free: DropObj,
}

#[link(name = "dl")]
unsafe extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> Obj;
    fn dlsym(handle: Obj, symbol: *const c_char) -> Obj;
}

fn library() -> Option<&'static Gio> {
    static API: OnceLock<Option<Gio>> = OnceLock::new();
    // SAFETY: fixed public Linux libgio ABI. Keep the library loaded for
    // the lifetime of its function pointers and GLib's registered types.
    API.get_or_init(|| unsafe {
        let handle = dlopen(c"libgio-2.0.so.0".as_ptr(), 2);
        if handle.is_null() {
            return None;
        }
        macro_rules! symbol {
            ($symbol:literal) => {{
                let address = dlsym(handle, $symbol.as_ptr());
                if address.is_null() {
                    return None;
                }
                std::mem::transmute(address)
            }};
        }
        Some(Gio {
            bus: symbol!(c"g_bus_get_sync"),
            remote_error: symbol!(c"g_dbus_error_get_remote_error"),
            free_error: symbol!(c"g_error_free"),
            call: symbol!(c"g_dbus_connection_call_sync"),
            call_fd: symbol!(c"g_dbus_connection_call_with_unix_fd_list_sync"),
            unique_name: symbol!(c"g_dbus_connection_get_unique_name"),
            subscribe: symbol!(c"g_dbus_connection_signal_subscribe"),
            unsubscribe: symbol!(c"g_dbus_connection_signal_unsubscribe"),
            iterate: symbol!(c"g_main_context_iteration"),
            fd_list: symbol!(c"g_unix_fd_list_new"),
            append_fd: symbol!(c"g_unix_fd_list_append"),
            new_handle: symbol!(c"g_variant_new_handle"),
            new_variant: symbol!(c"g_variant_new_variant"),
            new_entry: symbol!(c"g_variant_new_dict_entry"),
            new_array: symbol!(c"g_variant_new_array"),
            child: symbol!(c"g_variant_get_child_value"),
            new_uint: symbol!(c"g_variant_new_uint32"),
            uint_value: symbol!(c"g_variant_get_uint32"),
            text: symbol!(c"g_variant_get_string"),
            filename_to_uri: symbol!(c"g_filename_to_uri"),
            strings: symbol!(c"g_variant_new_strv"),
            string: symbol!(c"g_variant_new_string"),
            tuple: symbol!(c"g_variant_new_tuple"),
            variant_type: symbol!(c"g_variant_get_type_string"),
            unref_variant: symbol!(c"g_variant_unref"),
            unref_object: symbol!(c"g_object_unref"),
            free: symbol!(c"g_free"),
        })
    })
    .as_ref()
}

pub(super) fn valid_session_address(address: &str) -> bool {
    (address
        .strip_prefix("unix:path=")
        .is_some_and(|location| location.starts_with('/'))
        || address
            .strip_prefix("unix:abstract=")
            .is_some_and(|location| !location.is_empty() && !location.starts_with(',')))
        && address.len() <= 4096
        && !address.contains(';')
        && !address.bytes().any(|byte| byte.is_ascii_control())
}

pub(super) fn reveal(
    path: &Path,
    target: BorrowedFd<'_>,
    nonce: u128,
    before_dispatch: impl FnOnce() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let gio = library().ok_or(FAIL)?;
    let filename = CString::new(path.as_os_str().as_bytes()).map_err(|_| FAIL)?;
    let address = std::env::var("DBUS_SESSION_BUS_ADDRESS").map_err(|_| FAIL)?;
    // Never autolaunch a bus or accept a nonlocal or multiple addresses.
    if !path.is_absolute() || !valid_session_address(&address) {
        return Err(FAIL);
    }
    // SAFETY: each argument stays alive for its call. GVariant takes ownership
    // of the floating children and call_sync consumes the floating tuple.
    // Returned URI, connection, and reply have one owned reference each.
    unsafe {
        let bus = (gio.bus)(2, null_mut(), null_mut());
        if bus.is_null() {
            return Err(FAIL);
        }
        let owner = match select_provider(gio, bus) {
            Some(Provider::Portal(owner)) => {
                let result = portal(gio, bus, &owner, target, nonce, before_dispatch);
                (gio.unref_object)(bus);
                return result;
            }
            Some(Provider::Manager(owner)) => owner,
            None => {
                (gio.unref_object)(bus);
                return Err("NATIVE_DESKTOP_REVEAL_UNAVAILABLE");
            }
        };
        let uri = (gio.filename_to_uri)(filename.as_ptr(), std::ptr::null(), null_mut());
        if uri.is_null() {
            (gio.unref_object)(bus);
            return Err(FAIL);
        }
        if !current_owner(gio, bus, FILE_MANAGER, &owner) {
            (gio.free)(uri.cast());
            (gio.unref_object)(bus);
            return Err("NATIVE_DESKTOP_REVEAL_UNAVAILABLE");
        }
        if let Err(error) = before_dispatch() {
            (gio.free)(uri.cast());
            (gio.unref_object)(bus);
            return Err(error);
        }
        let uris = [uri.cast_const()];
        let values = [(gio.strings)(uris.as_ptr(), 1), (gio.string)(c"".as_ptr())];
        (gio.free)(uri.cast());
        let args = (gio.tuple)(values.as_ptr(), values.len());
        let reply = (gio.call)(
            bus,
            owner.as_ptr(),
            c"/org/freedesktop/FileManager1".as_ptr(),
            FILE_MANAGER.as_ptr(),
            c"ShowItems".as_ptr(),
            args,
            null_mut(),
            0,
            3_000,
            null_mut(),
            null_mut(),
        );
        let accepted = !reply.is_null() && CStr::from_ptr((gio.variant_type)(reply)) == c"()";
        if !reply.is_null() {
            (gio.unref_variant)(reply);
        }
        (gio.unref_object)(bus);
        if accepted { Ok(()) } else { Err(FAIL) }
    }
}

const FAIL: &str = "NATIVE_DESKTOP_REVEAL_OUTCOME_UNKNOWN";
const PORTAL: &CStr = c"org.freedesktop.portal.Desktop";
const PORTAL_PATH: &CStr = c"/org/freedesktop/portal/desktop";
const REQUEST: &CStr = c"org.freedesktop.portal.Request";
const DAEMON: &CStr = c"org.freedesktop.DBus";

const FILE_MANAGER: &CStr = c"org.freedesktop.FileManager1";
const OPEN_URI: &CStr = c"org.freedesktop.portal.OpenURI";

enum Provider {
    Portal(CString),
    Manager(CString),
}

#[derive(Clone, Copy)]
enum Query {
    Owner,
    Activate,
    Version,
}

// Only an explicit absence or unsupported provider allows selection of
// another one. Never use a timeout, denial, disconnection, or malformed
// reply as permission to fall through.
fn unavailable(query: Query, name: &CStr) -> bool {
    match query {
        Query::Owner => name == c"org.freedesktop.DBus.Error.NameHasNoOwner",
        Query::Activate => matches!(
            name.to_bytes(),
            b"org.freedesktop.DBus.Error.ServiceUnknown"
                | b"org.freedesktop.DBus.Error.Spawn.ServiceNotFound"
                | b"org.freedesktop.DBus.Error.Spawn.ExecFailed"
                | b"org.freedesktop.DBus.Error.Spawn.ForkFailed"
                | b"org.freedesktop.DBus.Error.Spawn.ChildExited"
                | b"org.freedesktop.DBus.Error.Spawn.ChildSignaled"
        ),
        Query::Version => matches!(
            name.to_bytes(),
            b"org.freedesktop.DBus.Error.UnknownInterface"
                | b"org.freedesktop.DBus.Error.UnknownMethod"
                | b"org.freedesktop.DBus.Error.UnknownProperty"
                | b"org.freedesktop.DBus.Error.NotSupported"
        ),
    }
}

// Discovery and activation never send an item or URI. Get the unique name
// before probing OpenURI v3. Both the subscription and the sole effect
// target that peer, not a replacement for the well-known name.
unsafe fn query(g: &Gio, bus: Obj, kind: Query, name: &CStr) -> Result<Option<Obj>, ()> {
    unsafe {
        let daemon_path = c"/org/freedesktop/DBus";
        let (service, path, interface, method, params, timeout) = match kind {
            Query::Owner => {
                let arg = (g.string)(name.as_ptr());
                (
                    DAEMON,
                    daemon_path,
                    DAEMON,
                    c"GetNameOwner",
                    (g.tuple)(&arg, 1),
                    250,
                )
            }
            Query::Activate => {
                let args = [(g.string)(name.as_ptr()), (g.new_uint)(0)];
                (
                    DAEMON,
                    daemon_path,
                    DAEMON,
                    c"StartServiceByName",
                    (g.tuple)(args.as_ptr(), 2),
                    800,
                )
            }
            Query::Version => {
                let args = [
                    (g.string)(OPEN_URI.as_ptr()),
                    (g.string)(c"version".as_ptr()),
                ];
                (
                    name,
                    PORTAL_PATH,
                    c"org.freedesktop.DBus.Properties",
                    c"Get",
                    (g.tuple)(args.as_ptr(), 2),
                    500,
                )
            }
        };
        let mut error = null_mut();
        let reply = (g.call)(
            bus,
            service.as_ptr(),
            path.as_ptr(),
            interface.as_ptr(),
            method.as_ptr(),
            params,
            null_mut(),
            0,
            timeout,
            null_mut(),
            &mut error,
        );
        if !reply.is_null() {
            return Ok(Some(reply));
        }
        if error.is_null() {
            return Err(());
        }
        let remote = (g.remote_error)(error);
        (g.free_error)(error);
        if remote.is_null() {
            return Err(());
        }
        let absent = unavailable(kind, CStr::from_ptr(remote));
        (g.free)(remote.cast());
        if absent { Ok(None) } else { Err(()) }
    }
}

unsafe fn owner(g: &Gio, bus: Obj, name: &CStr) -> Result<Option<CString>, ()> {
    unsafe {
        let Some(reply) = query(g, bus, Query::Owner, name)? else {
            return Ok(None);
        };
        let id = if CStr::from_ptr((g.variant_type)(reply)) == c"(s)" {
            let field = (g.child)(reply, 0);
            let found = CStr::from_ptr((g.text)(field, null_mut()));
            let unique = (found.to_bytes().starts_with(b":") && found.to_bytes().len() <= 255)
                .then(|| found.to_owned());
            (g.unref_variant)(field);
            unique
        } else {
            None
        };
        (g.unref_variant)(reply);
        id.map(Some).ok_or(())
    }
}

unsafe fn current_owner(g: &Gio, bus: Obj, name: &CStr, expected: &CStr) -> bool {
    unsafe { owner(g, bus, name).is_ok_and(|id| id.as_deref() == Some(expected)) }
}

unsafe fn activate(g: &Gio, bus: Obj, name: &CStr) -> Result<Option<CString>, ()> {
    unsafe {
        if let Some(id) = owner(g, bus, name)? {
            return Ok(Some(id));
        }
        let Some(reply) = query(g, bus, Query::Activate, name)? else {
            return Ok(None);
        };
        let accepted = CStr::from_ptr((g.variant_type)(reply)) == c"(u)" && {
            let status = (g.child)(reply, 0);
            let ok = matches!((g.uint_value)(status), 1 | 2);
            (g.unref_variant)(status);
            ok
        };
        (g.unref_variant)(reply);
        if !accepted {
            return Err(());
        }
        owner(g, bus, name)?.map(Some).ok_or(())
    }
}

unsafe fn select_provider(g: &Gio, bus: Obj) -> Option<Provider> {
    unsafe {
        if let Some(id) = activate(g, bus, PORTAL).ok()? {
            let version = query(g, bus, Query::Version, &id).ok()?;
            let supported = if let Some(reply) = version {
                let usable = version_supports_directory(g, reply);
                (g.unref_variant)(reply);
                usable?
            } else {
                false
            };
            if supported {
                return Some(Provider::Portal(id));
            }
            if !current_owner(g, bus, PORTAL, &id) {
                return None;
            }
        }
        activate(g, bus, FILE_MANAGER).ok()?.map(Provider::Manager)
    }
}

unsafe fn version_supports_directory(g: &Gio, reply: Obj) -> Option<bool> {
    unsafe {
        if CStr::from_ptr((g.variant_type)(reply)) != c"(v)" {
            return None;
        }
        let boxed = (g.child)(reply, 0);
        let version = (g.child)(boxed, 0);
        let ok = (CStr::from_ptr((g.variant_type)(version)) == c"u")
            .then(|| (g.uint_value)(version) >= 3);
        (g.unref_variant)(version);
        (g.unref_variant)(boxed);
        ok
    }
}

struct Response {
    sender: OnceLock<CString>,
    status: AtomicU8,
}

// The subscription owns one ref until GLib destroys it. Never pass a
// pointer to a stack object through an asynchronous signal.
unsafe extern "C" fn on_response(
    _: Obj,
    sender: Char,
    _: Char,
    _: Char,
    _: Char,
    params: Obj,
    data: Obj,
) {
    unsafe {
        let state = &*data.cast::<Response>();
        let Some(g) = library() else {
            return;
        };
        let success = !sender.is_null()
            && state.sender.set(CStr::from_ptr(sender).into()).is_ok()
            && !params.is_null()
            && CStr::from_ptr((g.variant_type)(params)) == c"(ua{sv})"
            && {
                let code = (g.child)(params, 0);
                let ok = (g.uint_value)(code) == 0;
                (g.unref_variant)(code);
                ok
            };
        let _ = state.status.compare_exchange(
            0,
            if success { 1 } else { 2 },
            Ordering::Release,
            Ordering::Relaxed,
        );
    }
}

unsafe extern "C" fn free_response(data: Obj) {
    unsafe {
        drop(std::sync::Arc::from_raw(data.cast::<Response>()));
    }
}

unsafe fn portal_arguments(g: &Gio, token: &CStr) -> Obj {
    unsafe {
        let key = (g.string)(c"handle_token".as_ptr());
        let value = (g.new_variant)((g.string)(token.as_ptr()));
        let field = (g.new_entry)(key, value);
        let options = (g.new_array)(c"{sv}".as_ptr(), &field, 1);
        let args = [(g.string)(c"".as_ptr()), (g.new_handle)(0), options];
        (g.tuple)(args.as_ptr(), args.len())
    }
}

unsafe fn portal(
    g: &Gio,
    bus: Obj,
    peer: &CStr,
    target: BorrowedFd<'_>,
    nonce: u128,
    start: impl FnOnce() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    use std::sync::Arc;
    // The private, one-shot action process owns this session connection and
    // has no GLib thread-default context override. Correlate both the returned
    // handle and Response signal to this connection's unique request path.
    unsafe {
        let name = (g.unique_name)(bus);
        if name.is_null() {
            return Err(FAIL);
        }
        let name = CStr::from_ptr(name)
            .to_str()
            .map_err(|_| FAIL)?
            .strip_prefix(':')
            .ok_or(FAIL)?;
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
            return Err(FAIL);
        }
        let sender = name.replace('.', "_");
        let token = CString::new(format!("relai_{nonce:032x}")).map_err(|_| FAIL)?;
        let path = CString::new(format!(
            "/org/freedesktop/portal/desktop/request/{sender}/{}",
            token.to_str().map_err(|_| FAIL)?
        ))
        .map_err(|_| FAIL)?;
        let list = (g.fd_list)();
        if list.is_null() {
            return Err(FAIL);
        }
        if (g.append_fd)(list, target.as_raw_fd(), null_mut()) != 0 {
            (g.unref_object)(list);
            return Err(FAIL);
        }
        let state = Arc::new(Response {
            sender: OnceLock::new(),
            status: AtomicU8::new(0),
        });
        let data = Arc::into_raw(state.clone()).cast_mut().cast();
        let id = (g.subscribe)(
            bus,
            peer.as_ptr(),
            REQUEST.as_ptr(),
            c"Response".as_ptr(),
            path.as_ptr(),
            std::ptr::null(),
            0,
            on_response,
            data,
            free_response,
        );
        if id == 0 {
            (g.unref_object)(list);
            free_response(data);
            return Err(FAIL);
        }
        let result = current_owner(g, bus, PORTAL, peer)
            .then_some(())
            .ok_or("NATIVE_DESKTOP_REVEAL_UNAVAILABLE")
            .and_then(|()| start())
            .and_then(|()| {
                let reply = (g.call_fd)(
                    bus,
                    peer.as_ptr(),
                    PORTAL_PATH.as_ptr(),
                    OPEN_URI.as_ptr(),
                    c"OpenDirectory".as_ptr(),
                    portal_arguments(g, &token),
                    null_mut(),
                    0,
                    1_500,
                    list,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                );
                if reply.is_null() {
                    return Err(FAIL);
                }
                let matched = CStr::from_ptr((g.variant_type)(reply)) == c"(o)" && {
                    let handle = (g.child)(reply, 0);
                    let valid = CStr::from_ptr((g.text)(handle, null_mut())) == path.as_c_str();
                    (g.unref_variant)(handle);
                    valid
                };
                (g.unref_variant)(reply);
                if !matched {
                    return Err(FAIL);
                }
                // A request handle is not proof of an accepted Reveal. Keep the
                // session connection alive until its targeted response arrives.
                let until = Instant::now() + Duration::from_millis(2_500);
                while state.status.load(Ordering::Acquire) == 0 && Instant::now() < until {
                    if (g.iterate)(null_mut(), 0) == 0 {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
                if state.status.load(Ordering::Acquire) == 1
                    && state.sender.get().is_some_and(|sender| {
                        sender.as_c_str() == peer && current_owner(g, bus, PORTAL, peer)
                    })
                {
                    Ok(())
                } else {
                    Err(FAIL)
                }
            });
        (g.unsubscribe)(bus, id);
        (g.unref_object)(list);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_address_excludes_fallbacks_and_nonlocal_buses() {
        assert!(valid_session_address("unix:path=/tmp/disposable,guid=0"));
        assert!(valid_session_address("unix:abstract=disposable"));
        for address in [
            "unix:abstract=,guid=0",
            "unix:path=/tmp/inert;autolaunch:",
            "tcp:host=example.invalid,port=7",
            "unix:path=/tmp/inert\n",
        ] {
            assert!(!valid_session_address(address));
        }
    }

    #[test]
    fn portal_dispatch_and_response_are_typed_without_a_session_bus() {
        let g = library().expect("Linux desktop requires libgio");
        // These are only GVariant operations. Do not initialize a connection,
        // select an item, or call an actual desktop endpoint in a unit test.
        unsafe {
            let args = portal_arguments(g, c"relai_fixture");
            assert_eq!(CStr::from_ptr((g.variant_type)(args)), c"(sha{sv})");
            (g.unref_variant)(args);
            let code = g.new_uint;
            assert!(unavailable(
                Query::Activate,
                c"org.freedesktop.DBus.Error.ServiceUnknown"
            ));
            assert!(unavailable(
                Query::Version,
                c"org.freedesktop.DBus.Error.UnknownInterface"
            ));
            assert!(unavailable(
                Query::Owner,
                c"org.freedesktop.DBus.Error.NameHasNoOwner"
            ));
            for query in [Query::Owner, Query::Activate, Query::Version] {
                for name in [
                    c"org.freedesktop.DBus.Error.AccessDenied",
                    c"org.freedesktop.DBus.Error.NoReply",
                    c"org.freedesktop.DBus.Error.TimedOut",
                    c"org.freedesktop.DBus.Error.Disconnected",
                ] {
                    assert!(!unavailable(query, name));
                }
            }
            for (value, allowed) in [
                (code(0), Some(false)),
                (code(2), Some(false)),
                (code(3), Some(true)),
                (code(5), Some(true)),
                ((g.string)(c"3".as_ptr()), None),
            ] {
                let boxed = (g.new_variant)(value);
                let reply = (g.tuple)(&boxed, 1);
                assert_eq!(version_supports_directory(g, reply), allowed);
                (g.unref_variant)(reply);
            }
            for (response, expected) in [(0, 1), (1, 2), (2, 2), (u32::MAX, 2)] {
                let values = [
                    code(response),
                    (g.new_array)(c"{sv}".as_ptr(), std::ptr::null(), 0),
                ];
                let reply = (g.tuple)(values.as_ptr(), values.len());
                let state = Response {
                    status: AtomicU8::new(0),
                    sender: OnceLock::new(),
                };
                let data = std::ptr::from_ref(&state).cast_mut().cast();
                on_response(
                    null_mut(),
                    c":1.6".as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    reply,
                    data,
                );
                assert_eq!(state.status.load(Ordering::Acquire), expected);
                assert_eq!(state.sender.get().unwrap().as_c_str(), c":1.6");
                (g.unref_variant)(reply);
            }
        }
    }
}
