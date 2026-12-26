//! Native menu action available only to the measured Portable generation.
//! No renderer callback can choose or supply this action.
use crate::{Backend, DASHBOARD, dashboard_document};
use relai_config_domain::ConfigLocation;
use relai_mcp::{NativePortableMain, desktop_service::ServiceIdleDrain};
use std::{
    io,
    sync::{Arc, Mutex},
};
use tauri::{
    App, Manager, WebviewWindow,
    menu::{Menu, MenuItem, Submenu},
};
use windows_sys::{
    Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MB_YESNO, MessageBoxW,
    },
    core::w,
};

const RESTART: &str = "relai-native-portable-restart";

pub(super) fn claim(source: Option<&ConfigLocation>) -> io::Result<Option<NativePortableMain>> {
    let path = std::env::current_exe()?;
    let root = path
        .parent()
        .ok_or_else(|| io::Error::other("Native desktop package unavailable."))?;
    match root.join("relai-portable-owner.exe").symlink_metadata() {
        // An ordinary installer/ZIP retains its original direct startup.
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(io::Error::other("Native Portable owner unavailable.")),
        Ok(_) => {
            // The measured launcher separates opaque arguments. Never parse
            // this data as flags, roots, credentials, or generation intent.
            let mut args = std::env::args_os().skip(1);
            if let Some(separator) = args.next()
                && (separator != "--" || args.next().is_none())
            {
                return Err(io::Error::other(
                    "Native Portable argument envelope unavailable.",
                ));
            }
            NativePortableMain::claim(
                source.ok_or_else(|| io::Error::other("Native Portable profile unavailable."))?,
            )
            .map(Some)
        }
    }
}

pub(super) fn attach(
    app: &App,
    window: &WebviewWindow,
    peer: NativePortableMain,
) -> tauri::Result<()> {
    let restart = MenuItem::with_id(app, RESTART, "Restart Rel.AI…", true, None::<&str>)?;
    let submenu = Submenu::with_items(app, "Rel.AI", true, &[&restart])?;
    let menu = Menu::new(app)?;
    if let Some(existing) = window.menu() {
        for item in existing.items()? {
            menu.append(&item)?;
        }
    }
    menu.append(&submenu)?;
    window.set_menu(menu)?;
    let active = Arc::new(Mutex::new(Some(peer)));
    window.on_menu_event(move |raw, event| {
        if event.id.as_ref() != RESTART || raw.label() != DASHBOARD {
            return;
        }
        let Some(window) = raw.get_webview_window(DASHBOARD) else {
            return;
        };
        if raw.hwnd().ok() != window.hwnd().ok() {
            return;
        }
        let keep = Arc::clone(&active);
        let initiate = window.clone();
        let _ = window.run_on_main_thread(move || {
            let Some(hwnd) = trusted(&initiate) else {
                return;
            };
            let mut slot = match keep.try_lock() {
                Ok(slot) => slot,
                Err(_) => return,
            };
            if !slot.as_ref().is_some_and(NativePortableMain::current) {
                return;
            }
            // Native modal; the former service is never changed on Cancel.
            if unsafe {
                MessageBoxW(
                    hwnd,
                    w!("Restart Rel.AI and keep your current local data?"),
                    w!("Restart Rel.AI"),
                    MB_YESNO | MB_ICONINFORMATION,
                )
            } != IDYES
                || trusted(&initiate).is_none()
            {
                return;
            }
            let Some(peer) = slot.take() else {
                return;
            };
            drop(slot);
            let backend = initiate.state::<Backend>();
            let service = Arc::clone(&backend.service);
            let Some(resources) = backend.service_resources.clone() else {
                return;
            };
            let app = initiate.app_handle().clone();
            tauri::async_runtime::spawn_blocking(move || {
                let result = match peer.epoch() {
                    Ok(epoch) => match service.drain_for_restart(&resources) {
                        ServiceIdleDrain::Drained => {
                            if peer.finish_restart(epoch).is_ok() {
                                app.exit(118);
                            } else {
                                // A drain without the launcher ACK is not
                                // authorization to relaunch or try again.
                                app.exit(78);
                            }
                            return;
                        }
                        ServiceIdleDrain::Busy => Some(peer),
                        ServiceIdleDrain::Unavailable => None,
                    },
                    Err(_) => None,
                };
                let busy = result.is_some();
                if let Some(peer) = result
                    && let Ok(mut slot) = keep.lock()
                {
                    // Only a new explicit menu gesture after verified Busy
                    // can try again. Unknown never reopens the actor.
                    *slot = Some(peer);
                }
                let show = initiate.clone();
                let _ = initiate.run_on_main_thread(move || {
                    if let Some(hwnd) = trusted(&show) {
                        let message = if busy {
                            w!("Finish or cancel active Work before restarting.")
                        } else {
                            w!("Could not confirm a safe restart. Close Rel.AI normally.")
                        };
                        unsafe {
                            MessageBoxW(hwnd, message, w!("Restart Rel.AI"), MB_OK | MB_ICONERROR);
                        }
                    }
                });
            });
        });
    });
    Ok(())
}

fn trusted(window: &WebviewWindow) -> Option<windows_sys::Win32::Foundation::HWND> {
    if window.label() != DASHBOARD || !window.url().is_ok_and(|url| dashboard_document(&url)) {
        return None;
    }
    let hwnd = window.hwnd().ok()?.0;
    (!hwnd.is_null() && unsafe { GetForegroundWindow() } == hwnd).then_some(hwnd)
}
