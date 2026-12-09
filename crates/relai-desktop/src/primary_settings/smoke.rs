//! Isolated smoke binary only. Drive the actual Win32 menu command ID and the
//! very HWND of its owned modal; no global search, input hooks or other windows.
use super::Outcome;
use relai_mcp::desktop_credential_owner::{RuntimeKey, Vault};
use std::{
    path::Path,
    sync::atomic::{AtomicU8, Ordering},
};
use tauri::{Manager, WebviewWindow};
use windows_sys::{
    Win32::{Foundation::HWND, UI::WindowsAndMessaging::*},
    core::w,
};

static PHASE: AtomicU8 = AtomicU8::new(0);
const KEY: &[u8] = b"synthetic-primary-menu-only";
fn title(h: HMENU, position: u32) -> Option<String> {
    let mut name = [0u16; 100];
    let n = unsafe {
        GetMenuStringW(
            h,
            position,
            name.as_mut_ptr(),
            name.len() as i32,
            MF_BYPOSITION,
        )
    };
    (n > 0).then(|| String::from_utf16_lossy(&name[..n as usize]).replace('&', ""))
}
const PEER: &str = "tunnel_AlphaHandoff";
const PEER_KEY: &[u8] = b"synthetic-menu-peer-only";
const LEGACY: &[u8] = br#"{"version":1,"encryptedApiKey":"djEwZml4dHVyZQ=="}"#;
fn select(window: &WebviewWindow) -> bool {
    let label = if PHASE.load(Ordering::Acquire) <= 2 {
        "Set or replace primary runtime key…"
    } else {
        super::REMOVE_LABEL
    };
    let Ok(owner) = window.hwnd() else {
        return false;
    };
    let menu = unsafe { GetMenu(owner.0) };
    if menu.is_null() {
        return false;
    }
    for i in 0..unsafe { GetMenuItemCount(menu) } {
        if title(menu, i as u32).as_deref() != Some("Connection Settings") {
            continue;
        }
        let child = unsafe { GetSubMenu(menu, i) };
        if child.is_null() {
            return false;
        }
        for j in 0..unsafe { GetMenuItemCount(child) } {
            if title(child, j as u32).as_deref() != Some(label) {
                continue;
            }
            let id = unsafe { GetMenuItemID(child, j) };
            return id > 0
                && id <= u16::MAX as u32
                && unsafe { PostMessageW(owner.0, WM_COMMAND, id as usize, 0) } != 0;
        }
    }
    false
}
pub(in crate::primary_settings) fn drive_owned_modal(hwnd: HWND, edit: i32) {
    let phase = PHASE.load(Ordering::Acquire);
    if !matches!(phase, 1 | 2) {
        return;
    }
    let field = unsafe { GetDlgItem(hwnd, edit) };
    if field.is_null() || unsafe { GetWindowLongW(field, GWL_STYLE) } & ES_PASSWORD == 0 {
        unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
        return;
    }
    if phase == 2 {
        unsafe {
            SetDlgItemTextW(hwnd, edit, w!("synthetic-primary-menu-only"));
        }
    }
    let cmd = if phase == 1 { IDCANCEL } else { IDOK };
    unsafe { PostMessageW(hwnd, WM_COMMAND, cmd as usize, 0) };
}
// TaskDialogIndirect supplies the HWND of this specific owned confirmation.
// No global searches/hooks, key material, other windows or user input.
pub(in crate::primary_settings) unsafe extern "system" fn drive_owned_confirmation(
    hwnd: HWND,
    msg: u32,
    _: usize,
    _: isize,
    owner: isize,
) -> i32 {
    use windows_sys::Win32::UI::Controls::{TDM_CLICK_BUTTON, TDN_CREATED};
    if msg == TDN_CREATED as u32
        && !hwnd.is_null()
        && owner != 0
        && unsafe { GetWindow(hwnd, GW_OWNER) } as isize == owner
    {
        let id = match PHASE.load(Ordering::Acquire) {
            3 => IDCANCEL,
            4 | 5 => IDYES,
            _ => return 0,
        };
        unsafe { PostMessageW(hwnd, TDM_CLICK_BUTTON as u32, id as usize, 0) };
    }
    0
}
pub(crate) fn select_and_finish(window: WebviewWindow) {
    if PHASE
        .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Relaxed)
        .is_err()
    {
        return;
    }
    if window.set_focus().is_err() || !select(&window) {
        window.app_handle().exit(1)
    }
}
pub(in crate::primary_settings) fn finish(
    window: &WebviewWindow,
    result: Outcome,
    root: Option<&Path>,
) -> bool {
    let phase = PHASE.load(Ordering::Acquire);
    if !(1..=5).contains(&phase) {
        return false;
    }
    let safe = || -> Option<()> {
        let root = root?;
        // Normal setup in this binary accepted only a freshly created smoke home and
        // selected its .rel-ai-mcp directory; never follow an environment override.
        if root.file_name()? != ".rel-ai-mcp"
            || root.parent()?.file_name()? != "relai-config-health-fixture"
        {
            return None;
        }
        if phase == 1 {
            if result != Outcome::Cancelled
                || root
                    .join("native-windows-tunnel-vault.v3")
                    .try_exists()
                    .ok()?
                || root
                    .join("native-windows-tunnel-vault.owner")
                    .try_exists()
                    .ok()?
            {
                return None;
            }
            PHASE.store(2, Ordering::Release);
            return select(window).then_some(());
        }
        let vault = Vault::start(root).ok()?;
        let matches_key = |slot, expected: &[u8]| {
            vault
                .with_runtime_key(slot, |value| {
                    (value == expected)
                        .then_some(())
                        .ok_or_else(|| std::io::Error::other("synthetic mismatch"))
                })
                .is_ok()
        };
        let legacy = root.join("openai-tunnel-credentials.json");
        if phase == 2 {
            if result != Outcome::Saved || !matches_key("", KEY) || vault.status(PEER).ok()? {
                return None;
            }
            vault
                .store(PEER, RuntimeKey::take(PEER_KEY.to_vec()))
                .ok()?;
            // Only the newly created fixture; never overwrite an existing record.
            use std::io::Write;
            std::fs::File::create_new(&legacy)
                .ok()?
                .write_all(LEGACY)
                .ok()?;
            println!("RELAI_NATIVE_WINDOWS_PRIMARY_SETTINGS menu-modal-cancel-save-passed");
        } else {
            if !matches_key(PEER, PEER_KEY) || std::fs::read(&legacy).ok()?.as_slice() != LEGACY {
                return None;
            }
            match phase {
                3 if result == Outcome::Cancelled && matches_key("", KEY) => {}
                4 if result == Outcome::Removed && !vault.status("").ok()? => {}
                5 if result == Outcome::AlreadyAbsent && !vault.status("").ok()? => {}
                _ => return None,
            }
        }
        drop(vault);
        if phase < 5 {
            PHASE.store(phase + 1, Ordering::Release);
            return select(window).then_some(());
        }
        PHASE.store(6, Ordering::Release);
        println!("RELAI_NATIVE_WINDOWS_PRIMARY_REMOVAL menu-cancel-remove-absent-passed");
        println!("RELAI_NATIVE_DESKTOP_SMOKE_READY state=healthy workspaceCount=1");
        window.close().ok()
    };
    if safe().is_none() {
        window.app_handle().exit(1)
    }
    true
}
