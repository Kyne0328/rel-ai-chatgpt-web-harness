//! Windows standard dialog and masked EDIT, not a WebView. This local-only
//! implementation supports the vault's full 4,096 UTF-16-unit limit.
use relai_mcp::desktop_credential_owner::RuntimeKey;
use std::{
    cell::{Cell, RefCell},
    ptr,
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{EM_EMPTYUNDOBUFFER, EM_SETLIMITTEXT},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};
use zeroize::Zeroizing;

const EDIT: i32 = 1001;
const HELP: i32 = 1002;
thread_local! {
    static OWNER:Cell<HWND>=const{Cell::new(ptr::null_mut())};
    static LIVE:Cell<HWND>=const{Cell::new(ptr::null_mut())};
    static ENTRY:RefCell<Option<RuntimeKey>>=const{RefCell::new(None)};
}
pub(super) fn prompt(owner: HWND) -> Result<Option<RuntimeKey>, ()> {
    if owner.is_null()
        || OWNER.with(|o| {
            if o.get().is_null() {
                o.set(owner);
                false
            } else {
                true
            }
        })
    {
        return Err(());
    }
    let template = template();
    // SAFETY: the standard dialog template is DWORD-aligned and lives until
    // the modal loop returns. No pointer received from a window message is
    // dereferenced or used for form data; state is local to this GUI thread.
    let result = unsafe {
        DialogBoxIndirectParamW(
            GetModuleHandleW(ptr::null()),
            template.as_ptr().cast(),
            owner,
            Some(callback),
            0,
        )
    };
    OWNER.set(ptr::null_mut());
    LIVE.set(ptr::null_mut());
    let key = ENTRY.take();
    match result {
        n if n == IDOK as isize => key.map(Some).ok_or(()),
        n if n == IDCANCEL as isize => Ok(None),
        _ => Err(()),
    }
}
fn template() -> Vec<u32> {
    fn dword(out: &mut Vec<u16>, v: u32) {
        out.extend_from_slice(&[v as u16, (v >> 16) as u16])
    }
    fn string(out: &mut Vec<u16>, s: &str) {
        out.extend(s.encode_utf16());
        out.push(0)
    }
    fn control(out: &mut Vec<u16>, id: u16, class: u16, title: &str, rect: [u16; 4], style: u32) {
        if out.len() % 2 != 0 {
            out.push(0)
        }
        dword(out, WS_CHILD | WS_VISIBLE | style);
        dword(out, 0);
        out.extend(rect);
        out.extend([id, 0xffff, class]);
        string(out, title);
        out.push(0);
    }
    let mut w = Vec::new();
    dword(
        &mut w,
        WS_POPUP | WS_CAPTION | WS_SYSMENU | (DS_MODALFRAME | DS_SETFONT | DS_CENTER) as u32,
    );
    dword(&mut w, 0);
    w.extend([5, 0, 0, 256, 102, 0, 0]);
    string(&mut w, "Connection Settings");
    w.push(9);
    string(&mut w, "Segoe UI");
    control(
        &mut w,
        1000,
        0x82,
        "Primary tunnel runtime &key:",
        [10, 8, 232, 12],
        0,
    );
    control(
        &mut w,
        EDIT as u16,
        0x81,
        "",
        [10, 24, 234, 15],
        WS_TABSTOP | WS_BORDER | (ES_PASSWORD | ES_AUTOHSCROLL) as u32,
    );
    control(
        &mut w,
        HELP as u16,
        0x82,
        "12–4,096 characters; no spaces. This replaces only the primary key.",
        [10, 45, 234, 24],
        0,
    );
    control(
        &mut w,
        IDOK as u16,
        0x80,
        "&Save",
        [139, 77, 50, 15],
        WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
    );
    control(
        &mut w,
        IDCANCEL as u16,
        0x80,
        "Cancel",
        [194, 77, 50, 15],
        WS_TABSTOP,
    );
    if w.len() % 2 != 0 {
        w.push(0)
    }
    w.chunks_exact(2)
        .map(|w| u32::from(w[0]) | u32::from(w[1]) << 16)
        .collect()
}
fn wipe(hwnd: HWND) {
    unsafe {
        SetDlgItemTextW(hwnd, EDIT, w!(""));
        SendMessageW(GetDlgItem(hwnd, EDIT), EM_EMPTYUNDOBUFFER, 0, 0);
    }
}
unsafe extern "system" fn callback(hwnd: HWND, msg: u32, wp: WPARAM, _lp: LPARAM) -> isize {
    if msg == WM_INITDIALOG {
        if !LIVE.get().is_null()
            || OWNER.get().is_null()
            || unsafe { GetWindow(hwnd, GW_OWNER) } != OWNER.get()
        {
            return 0;
        }
        LIVE.set(hwnd);
        unsafe {
            SendMessageW(GetDlgItem(hwnd, EDIT), EM_SETLIMITTEXT, 4097, 0);
        }
        #[cfg(all(feature = "desktop-smoke", not(feature = "desktop-lifecycle-smoke")))]
        super::smoke::drive_owned_modal(hwnd, EDIT);
        return 1;
    }
    if LIVE.get() != hwnd {
        return 0;
    }
    let id = (wp & 0xffff) as i32;
    if msg == WM_CLOSE || (msg == WM_COMMAND && id == IDCANCEL) {
        wipe(hwnd);
        unsafe { EndDialog(hwnd, IDCANCEL as isize) };
        return 1;
    }
    if msg == WM_COMMAND && id == IDOK {
        let edit = unsafe { GetDlgItem(hwnd, EDIT) };
        let n = unsafe { GetWindowTextLengthW(edit) };
        if (12..=4096).contains(&n) {
            let mut data = Zeroizing::new(vec![0u16; n as usize + 1]);
            if unsafe { GetDlgItemTextW(hwnd, EDIT, data.as_mut_ptr(), n + 1) } == n as u32 {
                if let Some(key) = RuntimeKey::from_windows_entry(&data[..n as usize]) {
                    ENTRY.set(Some(key));
                    wipe(hwnd);
                    unsafe { EndDialog(hwnd, IDOK as isize) };
                    return 1;
                }
            }
        }
        unsafe {
            SetDlgItemTextW(
                hwnd,
                HELP,
                w!("Enter 12–4,096 characters with no spaces or control characters."),
            );
        }
        return 1;
    }
    0
}

/// Only this window owns the Windows common-controls confirmation. Cancel is
/// the default button; closing the dialog, Escape, and API failure never delete.
pub(super) fn confirm_removal(owner: HWND) -> Result<bool, ()> {
    use windows_sys::Win32::UI::Controls::{
        TASKDIALOGCONFIG, TDCBF_CANCEL_BUTTON, TDCBF_YES_BUTTON, TDF_ALLOW_DIALOG_CANCELLATION,
        TDF_POSITION_RELATIVE_TO_WINDOW, TaskDialogIndirect,
    };
    if owner.is_null() {
        return Err(());
    }
    let config = TASKDIALOGCONFIG {
        cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: owner,
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_POSITION_RELATIVE_TO_WINDOW,
        dwCommonButtons: TDCBF_YES_BUTTON | TDCBF_CANCEL_BUTTON,
        nDefaultButton: IDCANCEL,
        pszWindowTitle: w!("Connection Settings"),
        pszMainInstruction: w!("Remove the saved primary runtime key?"),
        pszContent: w!(
            "This removes only the key saved by the native Windows app. Other connections, earlier app credentials, and running services are unchanged."
        ),
        #[cfg(all(feature = "desktop-smoke", not(feature = "desktop-lifecycle-smoke")))]
        pfCallback: Some(super::smoke::drive_owned_confirmation),
        #[cfg(all(feature = "desktop-smoke", not(feature = "desktop-lifecycle-smoke")))]
        lpCallbackData: owner as isize,
        ..Default::default()
    };
    let mut button = 0;
    let hr = unsafe { TaskDialogIndirect(&config, &mut button, ptr::null_mut(), ptr::null_mut()) };
    match (hr, button) {
        (0, IDYES) => Ok(true),
        (0, IDCANCEL) => Ok(false),
        _ => Err(()),
    }
}
