//! Optional native Windows window menu. No WebView command, secret status
//! projection, JSON payload, alternate path/slot, startup edit, or tunnel launch.
mod dialog;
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
    App, Manager, WebviewWindow, WebviewWindowBuilder, Wry,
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
    Cancelled,
    Unavailable,
}
pub(super) fn attach<'a>(
    app: &App,
    builder: WebviewWindowBuilder<'a, Wry, App>,
    profile: Option<PathBuf>,
) -> tauri::Result<WebviewWindowBuilder<'a, Wry, App>> {
    let action = MenuItem::with_id(
        app,
        ID,
        "Set or replace primary runtime key…",
        true,
        None::<&str>,
    )?;
    let submenu = Submenu::with_items(app, "Connection Settings", true, &[&action])?;
    // Never append this credential action to an app-wide/shared menu.
    let menu = Menu::new(app)?;
    if let Some(existing) = app.menu() {
        for item in existing.items()? {
            menu.append(&item)?;
        }
    }
    menu.append(&submenu)?;
    let busy = Arc::new(AtomicBool::new(false));
    Ok(builder.menu(menu).on_menu_event(move |raw, event| {
        if event.id.as_ref() != ID || raw.label() != crate::DASHBOARD {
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
                    let outcome = edit(&run, hwnd, root.as_deref());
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
    }))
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
