//! CI-only observation. No native command or renderer permission is added.
use crate::dashboard_document;
use std::sync::OnceLock;
use tauri::{Manager, Runtime, Url, WebviewWindow};

static ORIGINAL_DOCUMENT: OnceLock<Url> = OnceLock::new();

pub(super) fn wait_for_second_launch<R: Runtime>(window: WebviewWindow<R>) {
    let Some(url) = window.url().ok().filter(dashboard_document) else {
        fail(&window, "ready document missing or untrusted");
        return;
    };
    if ORIGINAL_DOCUMENT.set(url).is_err() {
        return;
    }
    eprintln!("native lifecycle smoke: genuine dashboard rendered");
    if window.hide().is_err() {
        fail(&window, "hide request failed");
        return;
    }
    #[cfg(target_os = "linux")]
    crate::single_instance::after_visibility(window, false, hidden);
    #[cfg(windows)]
    {
        let result = match window.is_visible() {
            Ok(false) => Ok(()),
            Ok(true) => Err("window did not become hidden"),
            Err(_) => Err("window state unavailable"),
        };
        hidden(window, result);
    }
}

fn hidden<R: Runtime>(window: WebviewWindow<R>, result: Result<(), &'static str>) {
    match result {
        Ok(()) => println!("RELAI_NATIVE_SINGLE_INSTANCE_HIDDEN"),
        Err(stage) => fail(&window, stage),
    }
}

pub(super) fn on_activated<R: Runtime>(window: WebviewWindow<R>, result: Result<(), &'static str>) {
    if let Err(stage) = result {
        fail(&window, stage);
        return;
    }
    let Some(original) = ORIGINAL_DOCUMENT.get() else {
        fail(
            &window,
            "activation arrived before the genuine dashboard was observed",
        );
        return;
    };
    if window.url().ok().as_ref() != Some(original) {
        fail(&window, "original dashboard URL changed");
        return;
    }
    if !matches!(window.is_visible(), Ok(true)) || !matches!(window.is_minimized(), Ok(false)) {
        fail(&window, "restored dashboard is not visible and unminimized");
        return;
    }
    // The compositor can decline focus theft. Prove visibility and successful
    // focus request on the original window, not OS-granted foreground focus.
    println!("RELAI_NATIVE_SINGLE_INSTANCE_RESTORED");
    #[cfg(target_os = "linux")]
    glib::idle_add_local_once(move || close(&window));
    #[cfg(windows)]
    close(&window);
}

fn close<R: Runtime>(window: &WebviewWindow<R>) {
    if window.close().is_err() {
        fail(window, "close request failed");
    }
}

fn fail<R: Runtime>(window: &WebviewWindow<R>, phase: &'static str) {
    eprintln!("native lifecycle smoke: {phase}");
    window.app_handle().exit(1);
}
