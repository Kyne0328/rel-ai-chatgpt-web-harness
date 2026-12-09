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
        if let Err(stage) = result {
            fail(&window, stage);
            return;
        }
        // Only the dedicated lifecycle build can identify the runtime of this
        // exact isolated WebView. The test acquires a wait handle before it
        // makes the second launch; do not enumerate desktop/Edge processes.
        let observed = window.clone();
        if window
            .with_webview(move |view| {
                let mut pid = 0;
                // SAFETY: Tauri invokes this on the WebView thread with its live
                // controller. BrowserProcessId writes a single u32 to this buffer.
                let result = unsafe {
                    view.controller()
                        .CoreWebView2()
                        .and_then(|core| core.BrowserProcessId(&mut pid))
                };
                if result.is_err() || pid == 0 {
                    fail(&observed, "isolated WebView2 browser PID unavailable");
                    return;
                }
                println!("RELAI_NATIVE_SINGLE_INSTANCE_BROWSER_PID={pid}");
                hidden(observed, Ok(()));
            })
            .is_err()
        {
            fail(
                &window,
                "could not inspect the isolated WebView2 controller",
            );
        }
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
    // A valid user resize below the stock Electron floor must survive native
    // close/flush and reopen. Read the real client size after the WM applies it.
    if window
        .set_size(tauri::LogicalSize::new(650., 450.))
        .is_err()
    {
        fail(&window, "compact resize request failed");
        return;
    }
    let sample = window.clone();
    if std::thread::Builder::new()
        .name("smoke-observe-dashboard-resize".into())
        .spawn(move || {
            use std::time::{Duration, Instant};
            let end = Instant::now() + Duration::from_secs(3);
            loop {
                if let (Ok(size), Ok(scale)) = (sample.inner_size(), sample.scale_factor())
                    && scale.is_finite()
                    && scale > 0.
                {
                    let size = size.to_logical::<f64>(scale);
                    if (size.width - 650.).abs() <= 2. && (size.height - 450.).abs() <= 2. {
                        println!("RELAI_NATIVE_COMPACT_RESIZE_OBSERVED");
                        let original = sample.clone();
                        if sample.run_on_main_thread(move || close(&original)).is_err() {
                            fail(&sample, "could not close after observing compact resize");
                        }
                        return;
                    }
                }
                if Instant::now() >= end {
                    fail(
                        &sample,
                        "native dashboard did not reach the requested compact client size",
                    );
                    return;
                }
                std::thread::sleep(Duration::from_millis(16));
            }
        })
        .is_err()
    {
        fail(&window, "could not observe compact resize");
    }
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
