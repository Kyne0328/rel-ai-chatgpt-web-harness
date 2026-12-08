//! An explicit, configured-directory-only desktop action, not an MCP tool.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum ProjectFolderResult {
    Opened,
    NotFound,
    Unavailable,
    Unsupported,
}

impl ProjectFolderResult {
    pub fn unsupported() -> Self {
        Self::Unsupported
    }
}

#[cfg(target_os = "linux")]
pub(super) fn show(folder: &std::path::Path) -> std::io::Result<()> {
    use std::{
        ffi::{CString, c_char, c_void},
        io,
        os::unix::ffi::OsStrExt,
        ptr::null_mut,
        sync::OnceLock,
    };
    type Obj = *mut c_void;
    #[repr(C)]
    struct GList {
        data: Obj,
        next: *mut GList,
        prev: *mut GList,
    }
    struct Gio {
        default_for_type: unsafe extern "C" fn(*const c_char, i32) -> Obj,
        file: unsafe extern "C" fn(*const c_char) -> Obj,
        launch: unsafe extern "C" fn(Obj, *mut GList, Obj, *mut Obj) -> i32,
        unref: unsafe extern "C" fn(Obj),
    }
    #[link(name = "dl")]
    unsafe extern "C" {
        fn dlopen(name: *const c_char, flags: i32) -> Obj;
        fn dlsym(handle: Obj, symbol: *const c_char) -> Obj;
    }
    static API: OnceLock<Option<Gio>> = OnceLock::new();
    let fail = || io::Error::other("File manager unavailable.");
    let path = CString::new(folder.as_os_str().as_bytes()).map_err(|_| fail())?;
    // Desktop installations already include GIO. Load lazily: headless MCP
    // users on a minimal host do not need to install a graphical platform.
    let api = API
        .get_or_init(|| unsafe {
            let handle = dlopen(c"libgio-2.0.so.0".as_ptr(), 2);
            if handle.is_null() {
                return None;
            }
            macro_rules! symbol {
                ($name:expr, $signature:ty) => {{
                    let address = dlsym(handle, $name.as_ptr());
                    if address.is_null() {
                        return None;
                    }
                    std::mem::transmute::<Obj, $signature>(address)
                }};
            }
            // SAFETY: exact public GIO ABI; a retained module reference keeps
            // the functions and GLib's process-global type registry alive.
            Some(Gio {
                default_for_type: symbol!(
                    c"g_app_info_get_default_for_type",
                    unsafe extern "C" fn(*const c_char, i32) -> Obj
                ),
                file: symbol!(
                    c"g_file_new_for_path",
                    unsafe extern "C" fn(*const c_char) -> Obj
                ),
                launch: symbol!(
                    c"g_app_info_launch",
                    unsafe extern "C" fn(Obj, *mut GList, Obj, *mut Obj) -> i32
                ),
                unref: symbol!(c"g_object_unref", unsafe extern "C" fn(Obj)),
            })
        })
        .as_ref()
        .ok_or_else(fail)?;
    // Explicitly select the user's directory handler, not the file's handler,
    // so a late path change cannot switch to executing an associated program.
    // SAFETY: both objects owned by this call; one borrowed GList node lives
    // through launch. No string is interpreted as a shell command.
    unsafe {
        let app = (api.default_for_type)(c"inode/directory".as_ptr(), 0);
        if app.is_null() {
            return Err(fail());
        }
        let file = (api.file)(path.as_ptr());
        let ok = if file.is_null() {
            false
        } else {
            let mut files = GList {
                data: file,
                next: null_mut(),
                prev: null_mut(),
            };
            let launched = (api.launch)(app, &mut files, null_mut(), null_mut()) != 0;
            (api.unref)(file);
            launched
        };
        (api.unref)(app);
        if ok { Ok(()) } else { Err(fail()) }
    }
}

#[cfg(target_os = "macos")]
pub(super) fn show(folder: &std::path::Path) -> std::io::Result<()> {
    use std::{
        ffi::{c_char, c_void},
        io,
        mem::transmute,
        os::unix::ffi::OsStrExt,
        ptr::null_mut,
    };
    type Obj = *mut c_void;
    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {
        #[link_name = "OBJC_CLASS_$_NSWorkspace"]
        static NS_WORKSPACE: u8;
    }
    #[link(name = "objc")]
    unsafe extern "C" {
        fn sel_registerName(name: *const c_char) -> Obj;
        fn objc_msgSend();
        fn objc_autoreleasePoolPush() -> Obj;
        fn objc_autoreleasePoolPop(pool: Obj);
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithBytes(
            allocator: Obj,
            bytes: *const u8,
            len: isize,
            encoding: u32,
            external: u8,
        ) -> Obj;
        fn CFRelease(value: Obj);
    }
    let bytes = folder.as_os_str().as_bytes();
    // NSWorkspace's file viewer API is safe off the main thread. No shell,
    // AppleScript, AppleEvents automation permission or generic file opener.
    // SAFETY: NSString is toll-free bridged with the retained CFString; the
    // following two Objective-C messages use their exact method signatures.
    let shown = unsafe {
        let pool = objc_autoreleasePoolPush();
        let path = CFStringCreateWithBytes(
            null_mut(),
            bytes.as_ptr(),
            bytes.len() as isize,
            0x08000100,
            0,
        );
        let shared: unsafe extern "C" fn(Obj, Obj) -> Obj =
            transmute(objc_msgSend as unsafe extern "C" fn());
        let select: unsafe extern "C" fn(Obj, Obj, Obj, Obj) -> i8 =
            transmute(objc_msgSend as unsafe extern "C" fn());
        let workspace = shared(
            (&raw const NS_WORKSPACE).cast_mut().cast(),
            sel_registerName(c"sharedWorkspace".as_ptr()),
        );
        let ok = !path.is_null()
            && !workspace.is_null()
            && select(
                workspace,
                sel_registerName(c"selectFile:inFileViewerRootedAtPath:".as_ptr()),
                null_mut(),
                path,
            ) != 0;
        if !path.is_null() {
            CFRelease(path);
        }
        objc_autoreleasePoolPop(pool);
        ok
    };
    if shown {
        Ok(())
    } else {
        Err(io::Error::other("File manager unavailable."))
    }
}

#[cfg(windows)]
pub(super) fn show(folder: &std::path::Path) -> std::io::Result<()> {
    use std::{
        ffi::c_void,
        io,
        os::windows::ffi::OsStrExt,
        ptr::{null, null_mut},
    };
    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(reserved: *mut c_void, flags: u32) -> i32;
        fn CoUninitialize();
    }
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            owner: *mut c_void,
            verb: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show: i32,
        ) -> isize;
    }
    let name: Vec<_> = folder.as_os_str().encode_wide().chain([0]).collect();
    let explore: Vec<_> = "explore".encode_utf16().chain([0]).collect();
    // The documented directory-specific verb (never default/open/runas); no
    // command line, URL or arguments. Unlike SHOpenFolderAndSelectItems with
    // zero children this enters the folder instead of revealing it in its parent.
    relai_config_domain::PinnedWindowsDirectory::with_named_directory(folder, || unsafe {
        // SAFETY: all path components including the leaf remain pinned against
        // removal/rename; strings are nul-terminated and live through the call.
        let initialized = CoInitializeEx(null_mut(), 2);
        if initialized < 0 && initialized != 0x80010106u32 as i32 {
            return Err(io::Error::other("Shell unavailable."));
        }
        let accepted = ShellExecuteW(
            null_mut(),
            explore.as_ptr(),
            name.as_ptr(),
            null(),
            null(),
            1,
        ) > 32;
        if initialized >= 0 {
            CoUninitialize();
        }
        if accepted {
            Ok(())
        } else {
            Err(io::Error::other("File manager unavailable."))
        }
    })?
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
pub(super) fn show(_: &std::path::Path) -> std::io::Result<()> {
    Err(std::io::Error::other("Unsupported platform."))
}
