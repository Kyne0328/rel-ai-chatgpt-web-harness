//! CI-only observation. No native command or renderer permission is added.
use crate::dashboard_document;
use std::sync::OnceLock;
use tauri::{Runtime, Url, WebviewWindow};

static ORIGINAL_DOCUMENT: OnceLock<Url> = OnceLock::new();

pub(super) fn wait_for_second_launch<R: Runtime>(window: WebviewWindow<R>) {
    let Some(url) = window.url().ok().filter(dashboard_document) else {
        return;
    };
    if ORIGINAL_DOCUMENT.set(url).is_err() {
        return;
    }
    if window.hide().is_ok() && matches!(window.is_visible(), Ok(false)) {
        println!("RELAI_NATIVE_SINGLE_INSTANCE_HIDDEN");
    }
}

pub(super) fn on_activated<R: Runtime>(window: WebviewWindow<R>, focus_requested: bool) {
    let Some(original) = ORIGINAL_DOCUMENT.get() else {
        return;
    };
    if focus_requested
        && window.url().ok().as_ref() == Some(original)
        && matches!(window.is_visible(), Ok(true))
    {
        // Window managers may reject focus stealing outside our control. Prove
        // visibility, unchanged document, and successful native focus request.
        println!("RELAI_NATIVE_SINGLE_INSTANCE_RESTORED");
        if window.close().is_err() {
            eprintln!("failed to close native dashboard");
        }
    }
}
