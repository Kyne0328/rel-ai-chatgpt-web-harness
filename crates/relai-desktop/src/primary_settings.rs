//! Optional native Windows window menu. No WebView command, secret status
//! projection, JSON payload, alternate path/slot, startup edit, or tunnel launch.
mod dialog;
mod geometry;
#[cfg(all(feature = "desktop-smoke", not(feature = "desktop-lifecycle-smoke")))]
pub(super) mod smoke;
use relai_config_domain::ConfigLocation;
use relai_mcp::desktop_credential_owner::Vault;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::{
    App, Manager, WebviewWindow,
    menu::{Menu, MenuItem, Submenu},
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{
        GetForegroundWindow, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MessageBoxW,
    },
};
use windows_sys::core::w;
const ID: &str = "relai-native-primary-runtime-key";
const REMOVE_ID: &str = "relai-native-remove-primary-runtime-key";
const REMOVE_LABEL: &str = "Remove saved primary runtime key…";
pub(super) fn profile(config: &ConfigLocation) -> Option<PathBuf> {
    // Desktop credentials use the process-selected state override or the user's
    // default state, not a renderer/config.json-supplied project or GUI profile.
    let p = config
        .state_override()
        .map(Path::to_owned)
        .unwrap_or_else(|| config.home().join(".rel-ai-mcp"));
    p.is_absolute().then_some(p)
}
#[derive(Copy, Clone, PartialEq, Eq)]
enum Outcome {
    Saved,
    Removed,
    AlreadyAbsent,
    RemoveUnavailable,
    Cancelled,
    Unavailable,
}
pub(super) fn attach(
    app: &App,
    window: &WebviewWindow,
    profile: Option<PathBuf>,
) -> tauri::Result<()> {
    let action = MenuItem::with_id(
        app,
        ID,
        "Set or replace primary runtime key…",
        true,
        None::<&str>,
    )?;
    let remove = MenuItem::with_id(app, REMOVE_ID, REMOVE_LABEL, true, None::<&str>)?;
    let submenu = Submenu::with_items(app, "Connection Settings", true, &[&action, &remove])?;
    // Never append this credential action to an app-wide/shared menu.
    let menu = Menu::new(app)?;
    if let Some(existing) = window.menu() {
        for item in existing.items()? {
            menu.append(&item)?;
        }
    }
    menu.append(&submenu)?;
    let busy = Arc::new(AtomicBool::new(false));
    window.on_menu_event(move |raw, event| {
        let removal = match event.id.as_ref() {
            ID => false,
            REMOVE_ID => true,
            _ => return,
        };
        if raw.label() != crate::DASHBOARD {
            return;
        }
        let Some(window) = raw.get_webview_window(crate::DASHBOARD) else {
            return;
        };
        if raw.hwnd().ok() != window.hwnd().ok() || busy.swap(true, Ordering::AcqRel) {
            return;
        }
        let restore = Arc::clone(&busy);
        let reset = Arc::clone(&busy);
        let root = profile.clone();
        let run = window.clone();
        if window
            .run_on_main_thread(move || {
                if let Some(hwnd) = trusted(&run) {
                    let outcome = if removal {
                        remove_primary(&run, hwnd, root.as_deref())
                    } else {
                        edit(&run, hwnd, root.as_deref())
                    };
                    #[cfg(all(
                        feature = "desktop-smoke",
                        not(feature = "desktop-lifecycle-smoke")
                    ))]
                    if smoke::finish(&run, outcome, root.as_deref()) {
                        reset.store(false, Ordering::Release);
                        return;
                    }
                    // Only fixed, redacted text is shown on success/failure.
                    match outcome {
                        Outcome::Cancelled => {}
                        Outcome::Removed | Outcome::AlreadyAbsent | Outcome::RemoveUnavailable => {
                            let (message, flag) = match outcome {
                                Outcome::Removed => (
                                    w!("The saved primary runtime key was removed."),
                                    MB_ICONINFORMATION,
                                ),
                                Outcome::AlreadyAbsent => (
                                    w!("There was no saved primary runtime key to remove."),
                                    MB_ICONINFORMATION,
                                ),
                                _ => (
                                    w!("Could not confirm removal of the primary runtime key."),
                                    MB_ICONERROR,
                                ),
                            };
                            unsafe {
                                MessageBoxW(hwnd, message, w!("Connection Settings"), MB_OK | flag)
                            };
                        }
                        Outcome::Saved => {
                            unsafe {
                                MessageBoxW(
                                    hwnd,
                                    w!("The primary runtime key was saved securely."),
                                    w!("Connection Settings"),
                                    MB_OK | MB_ICONINFORMATION,
                                )
                            };
                        }
                        Outcome::Unavailable => {
                            unsafe {
                                MessageBoxW(
                                    hwnd,
                                    w!("Could not confirm that the primary runtime key was saved."),
                                    w!("Connection Settings"),
                                    MB_OK | MB_ICONERROR,
                                )
                            };
                        }
                    }
                }
                reset.store(false, Ordering::Release);
            })
            .is_err()
        {
            restore.store(false, Ordering::Release)
        }
    });
    // setup runs on the UI thread. Tauri/Wry applies the menu synchronously
    // there; compare the *same* HWND before/after, after normal placement and
    // prevent_overflow have already selected its client area.
    let before = window.inner_size().ok();
    window.set_menu(menu)?;
    if let Some(before) = before {
        restore_client_height(window, before);
    }
    Ok(())
}

fn restore_client_height(window: &WebviewWindow, before: tauri::PhysicalSize<u32>) {
    let (Ok(after), Ok(outer), Ok(origin), Ok(Some(monitor)), Ok(hwnd)) = (
        window.inner_size(),
        window.outer_size(),
        window.outer_position(),
        window.current_monitor(),
        window.hwnd(),
    ) else {
        return;
    };
    // A horizontal menu can change height; do not change the user's width or
    // correct an unrelated size/DPI transition. All dimensions are physical.
    if before.width != after.width || after.width == 0 || hwnd.0.is_null() {
        return;
    }
    let area = monitor.work_area();
    let Some((height, y)) = geometry::fit(
        before.height,
        after.height,
        outer.height,
        origin.y,
        area.position.y,
        area.size.height,
    ) else {
        return;
    };
    let Ok(width) = i32::try_from(outer.width) else {
        return;
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOZORDER, SetWindowPos,
    };
    // Actual outer frame + measured client loss handles varied DPI, theme and
    // menu wrapping. Preserve X/width, z-order and focus, and clamp vertically
    // before listening for placement persistence. No renderer/credential input.
    unsafe {
        SetWindowPos(
            hwnd.0,
            std::ptr::null_mut(),
            origin.x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOZORDER,
        )
    };
    #[cfg(feature = "desktop-smoke")]
    println!(
        "RELAI_NATIVE_MENU_CLIENT before={before:?} attached={after:?} restored={:?}",
        window.inner_size().ok()
    );
}

fn trusted(window: &WebviewWindow) -> Option<HWND> {
    if window.label() != crate::DASHBOARD
        || !window.url().is_ok_and(|u| crate::dashboard_document(&u))
    {
        return None;
    }
    let hwnd = window.hwnd().ok()?.0;
    (!hwnd.is_null() && unsafe { GetForegroundWindow() } == hwnd).then_some(hwnd)
}
fn edit(window: &WebviewWindow, hwnd: HWND, root: Option<&Path>) -> Outcome {
    let Some(root) = root else {
        return Outcome::Unavailable;
    };
    let key = match dialog::prompt(hwnd) {
        Ok(Some(key)) => key,
        Ok(None) => return Outcome::Cancelled,
        Err(()) => return Outcome::Unavailable,
    };
    // Recheck the trusted document and its owner after the modal exits. There
    // is deliberately no app/profile access before explicit successful input.
    if window.label() != crate::DASHBOARD
        || !window.url().is_ok_and(|u| crate::dashboard_document(&u))
        || !window.hwnd().is_ok_and(|h| h.0 == hwnd)
    {
        return Outcome::Unavailable;
    }
    if Vault::start(root).and_then(|v| v.store("", key)).is_ok() {
        Outcome::Saved
    } else {
        Outcome::Unavailable
    }
}

fn remove_primary(window: &WebviewWindow, hwnd: HWND, root: Option<&Path>) -> Outcome {
    // Prompt first: Cancel, closed, or unavailable must not open or create a vault.
    let Some(root) = root else {
        return Outcome::RemoveUnavailable;
    };
    match dialog::confirm_removal(hwnd) {
        Ok(false) => return Outcome::Cancelled,
        Err(()) => return Outcome::RemoveUnavailable,
        Ok(true) => {}
    }
    if window.label() != crate::DASHBOARD
        || !window.url().is_ok_and(|u| crate::dashboard_document(&u))
        || !window.hwnd().is_ok_and(|h| h.0 == hwnd)
    {
        return Outcome::RemoveUnavailable;
    }
    match Vault::start(root).and_then(|vault| vault.delete("")) {
        Ok(true) => Outcome::Removed,
        Ok(false) => Outcome::AlreadyAbsent,
        Err(_) => Outcome::RemoveUnavailable,
    }
}
