//! Native relaunch ownership for Windows and Linux D-Bus desktop sessions.
use crate::DASHBOARD;
use tauri::{Manager, Runtime, WebviewWindow, plugin::TauriPlugin};

pub(super) fn plugin<R: Runtime>() -> TauriPlugin<R> {
    tauri_plugin_single_instance::init(|app, _, _| {
        // Launch metadata is untrusted: no path, URL, action, or payload can
        // reach the renderer, config, or a new window through this boundary.
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            // The initial window opens already focused. If startup hasn't
            // created it yet (or quit destroyed it), do not create another.
            if let Some(window) = handle.get_webview_window(DASHBOARD) {
                let restored = restore(&window);
                #[cfg(feature = "desktop-lifecycle-smoke")]
                crate::single_instance_smoke::on_activated(window, restored.is_ok());
                #[cfg(not(feature = "desktop-lifecycle-smoke"))]
                let _ = restored;
            }
        });
    })
}

fn restore<R: Runtime>(window: &WebviewWindow<R>) -> tauri::Result<()> {
    window.show()?;
    if window.is_minimized()? {
        window.unminimize()?;
    }
    window.set_focus()
}

#[cfg(feature = "desktop-smoke")]
pub(super) fn smoke_context<R: Runtime>(mut context: tauri::Context<R>) -> tauri::Context<R> {
    let identifier = if cfg!(feature = "desktop-lifecycle-smoke") {
        "com.relai.mcp.smoke.lifecycle"
    } else {
        "com.relai.mcp.smoke"
    };
    assert_ne!(context.config().identifier, identifier);
    context.config_mut().identifier = identifier.into();
    context
}
