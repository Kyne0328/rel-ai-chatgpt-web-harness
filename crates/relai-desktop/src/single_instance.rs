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
                activate(window);
            }
        });
    })
}

type Activation = Result<(), &'static str>;

fn show_dashboard<R: Runtime>(window: &WebviewWindow<R>) -> Activation {
    window.show().map_err(|_| "show request failed")?;
    if window
        .is_minimized()
        .map_err(|_| "minimized state unavailable")?
    {
        window
            .unminimize()
            .map_err(|_| "unminimize request failed")?;
    }
    Ok(())
}

fn focus_dashboard<R: Runtime>(window: &WebviewWindow<R>) -> Activation {
    window.set_focus().map_err(|_| "focus request failed")
}

fn activation_finished<R: Runtime>(window: WebviewWindow<R>, result: Activation) {
    #[cfg(feature = "desktop-lifecycle-smoke")]
    crate::single_instance_smoke::on_activated(window, result);
    #[cfg(not(feature = "desktop-lifecycle-smoke"))]
    let _ = (window, result);
}

#[cfg(windows)]
fn activate<R: Runtime>(window: WebviewWindow<R>) {
    let result = show_dashboard(&window).and_then(|()| focus_dashboard(&window));
    activation_finished(window, result);
}

#[cfg(target_os = "linux")]
std::thread_local! {
    // Hold at most one pending activation, scoped to the desktop event loop.
    static ACTIVATE_PENDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(target_os = "linux")]
fn activate<R: Runtime>(window: WebviewWindow<R>) {
    if ACTIVATE_PENDING.with(|pending| pending.replace(true)) {
        return;
    }
    #[cfg(feature = "desktop-lifecycle-smoke")]
    eprintln!("native lifecycle smoke: activation delivered to primary");
    if let Err(error) = show_dashboard(&window) {
        ACTIVATE_PENDING.with(|pending| pending.set(false));
        activation_finished(window, Err(error));
        return;
    }
    // Tao queues GTK visibility and deiconify changes. It silently ignores
    // SetFocus while the underlying window is still hidden or minimized.
    after_visibility(window, true, |window, result| {
        ACTIVATE_PENDING.with(|pending| pending.set(false));
        let result = result.and_then(|()| focus_dashboard(&window));
        activation_finished(window, result);
    });
}

#[cfg(target_os = "linux")]
pub(super) fn after_visibility<R: Runtime>(
    window: WebviewWindow<R>,
    visible: bool,
    finished: impl FnOnce(WebviewWindow<R>, Activation) + 'static,
) {
    use std::time::{Duration, Instant};

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut finished = Some(finished);
    glib::timeout_add_local(Duration::from_millis(16), move || {
        let ready = window.is_visible().and_then(|current| {
            if current && visible {
                window.is_minimized().map(|minimized| !minimized)
            } else {
                Ok(current == visible)
            }
        });
        let result = match ready {
            Ok(true) => Ok(()),
            Ok(false) if Instant::now() < deadline => return glib::ControlFlow::Continue,
            Ok(false) if visible => Err("window did not become visible and restored"),
            Ok(false) => Err("window did not become hidden"),
            Err(_) => Err("window state unavailable"),
        };
        if let Some(finish) = finished.take() {
            finish(window.clone(), result);
        }
        glib::ControlFlow::Break
    });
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
