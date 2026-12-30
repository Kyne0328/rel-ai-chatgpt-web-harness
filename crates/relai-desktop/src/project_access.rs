//! The renderer may request one boolean change. Consent is collected in a
//! parented OS dialog; no renderer-supplied prompt, path, URL, credential or
//! "confirmed" flag is accepted. The running owner's writer performs the CAS.
use super::{Backend, DASHBOARD, dashboard_document};
use relai_mcp::{
    desktop_service::{DashboardSave, ServiceState},
    embedded::PrivacyStatus,
};
use std::sync::{Arc, Mutex};
use tauri::{State, WebviewWindow};

fn trusted(window: &WebviewWindow) -> bool {
    window.label() == DASHBOARD && window.url().is_ok_and(|url| dashboard_document(&url))
}

#[tauri::command]
pub(crate) async fn desktop_set_project_access(
    window: WebviewWindow,
    backend: State<'_, Backend>,
    expected: bool,
    enabled: bool,
) -> Result<DashboardSave, ()> {
    update_privacy(
        window,
        backend,
        PrivacyChoice::FileAccess,
        expected,
        enabled,
    )
    .await
}

// Deliberately a separate capability. A dashboard authorized to change a
// project cannot opt into diagnostic reporting through that permission.
#[tauri::command]
pub(crate) async fn desktop_set_diagnostic_telemetry(
    window: WebviewWindow,
    backend: State<'_, Backend>,
    expected: bool,
    enabled: bool,
) -> Result<DashboardSave, ()> {
    update_privacy(
        window,
        backend,
        PrivacyChoice::Diagnostics,
        expected,
        enabled,
    )
    .await
}

#[derive(Clone, Copy)]
enum PrivacyChoice {
    FileAccess,
    Diagnostics,
}

async fn update_privacy(
    window: WebviewWindow,
    backend: State<'_, Backend>,
    choice: PrivacyChoice,
    expected: bool,
    enabled: bool,
) -> Result<DashboardSave, ()> {
    if !trusted(&window) {
        return Err(());
    }
    let Some(resources) = backend.service_resources.clone() else {
        return Ok(DashboardSave::Unavailable);
    };
    let owner = Arc::clone(&backend.service);
    let embedded = Arc::clone(&backend.embedded);
    tauri::async_runtime::spawn_blocking(move || {
        // No service, profile or Dashboard lock is held over user interaction.
        static CONFIRMING: Mutex<()> = Mutex::new(());
        let Ok(_dialog) = CONFIRMING.try_lock() else {
            return Ok(DashboardSave::Busy);
        };
        let result = confirmed_change(
            expected,
            enabled,
            || {
                if !trusted(&window) || owner.status().state != ServiceState::Running {
                    return None;
                }
                match embedded.privacy_status() {
                    PrivacyStatus::Ready {
                        direct_filesystem,
                        diagnostic_telemetry,
                        ..
                    } => match choice {
                        PrivacyChoice::FileAccess => direct_filesystem,
                        PrivacyChoice::Diagnostics => diagnostic_telemetry,
                    },
                    _ => None,
                }
            },
            || match choice {
                PrivacyChoice::FileAccess => confirm_access(&window, enabled),
                PrivacyChoice::Diagnostics => native_confirm(
                    &window,
                    "Rel.AI · Diagnostic telemetry",
                    diagnostics_question(enabled),
                    if enabled {
                        "Turn on diagnostics"
                    } else {
                        "Turn off diagnostics"
                    },
                ),
            },
            || match choice {
                PrivacyChoice::FileAccess => {
                    owner.set_project_access(&resources, expected, enabled)
                }
                PrivacyChoice::Diagnostics => {
                    owner.set_diagnostic_telemetry(&resources, expected, enabled)
                }
            },
        );
        if !trusted(&window) {
            return Err(());
        }
        Ok(result)
    })
    .await
    .map_err(|_| ())?
}

fn confirmed_change(
    expected: bool,
    enabled: bool,
    observe: impl Fn() -> Option<bool>,
    ask: impl FnOnce() -> Result<bool, ()>,
    save: impl FnOnce() -> DashboardSave,
) -> DashboardSave {
    use DashboardSave::{Cancelled, Conflict, Invalid, Unavailable};
    if expected == enabled {
        return Invalid;
    }
    let check = || match observe() {
        Some(value) if value == expected => Ok(()),
        Some(_) => Err(Conflict),
        None => Err(Unavailable),
    };
    if let Err(reason) = check() {
        return reason;
    }
    match ask() {
        Ok(false) => return Cancelled,
        Err(()) => return Unavailable,
        Ok(true) => {}
    }
    if let Err(reason) = check() {
        return reason;
    }
    save()
}

fn question(enabled: bool) -> &'static str {
    if enabled {
        "Allow access outside projects?\n\nConnected clients will be able to work with ordinary local files outside your configured projects. Sensitive paths stay protected."
    } else {
        "Turn off access outside projects?\n\nConnected clients may lose access to local files they use outside your configured projects. Your projects and files will not be deleted."
    }
}

fn diagnostics_question(enabled: bool) -> &'static str {
    if enabled {
        "Turn on diagnostic telemetry?\n\nDiagnostic traces can be sent to the configured telemetry service. They can include project and tool identifiers, timings and complete command text. Common credential patterns are redacted, but other secrets in commands may remain.\n\nThis does not change required usage reporting."
    } else {
        "Turn off diagnostic telemetry?\n\nThis service will stop sending new diagnostic traces and clear queued diagnostic failures. This does not retract reports already sent or change required usage reporting."
    }
}

fn confirm_access(window: &WebviewWindow, enabled: bool) -> Result<bool, ()> {
    native_confirm(
        window,
        "Rel.AI · File access",
        question(enabled),
        if enabled {
            "Allow access"
        } else {
            "Turn off access"
        },
    )
}

// Only native owners call this function from a blocking task, never from IPC
// by name. Don't hold the service or configuration lock across a modal. Both
// folder selection and consent must use the same live dashboard parent.
pub(crate) fn with_dashboard_dialog<T: Send + 'static>(
    window: &WebviewWindow,
    show: impl FnOnce(&WebviewWindow) -> Result<T, ()> + Send + 'static,
) -> Result<T, ()> {
    static SHOWING: Mutex<()> = Mutex::new(());
    let _active = SHOWING.try_lock().map_err(|_| ())?;
    let parent = window.clone();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    window
        .run_on_main_thread(move || {
            let open = || {
                if !trusted(&parent) || !parent.is_focused().map_err(|_| ())? {
                    return Err(());
                }
                #[cfg(target_os = "linux")]
                let id = || parent.gtk_window().map_err(|_| ());
                #[cfg(windows)]
                let id = || {
                    let hwnd = parent.hwnd().map_err(|_| ())?.0;
                    (!hwnd.is_null()).then_some(hwnd).ok_or(())
                };
                #[cfg(target_os = "macos")]
                let id = || {
                    let ns_window = parent.ns_window().map_err(|_| ())?;
                    let ns_view = parent.ns_view().map_err(|_| ())?;
                    (!ns_window.is_null() && !ns_view.is_null())
                        .then_some((ns_window, ns_view))
                        .ok_or(())
                };
                let before = id()?;
                let response = show(&parent)?;
                if id()? != before || !trusted(&parent) {
                    return Err(());
                }
                Ok(response)
            };
            let _ = tx.send(open());
        })
        .map_err(|_| ())?;
    rx.recv().map_err(|_| ())?
}

fn valid_question(question: &str) -> bool {
    !question.trim().is_empty()
        && question.len() <= 1024
        && question
            .bytes()
            .all(|b| b == b'\n' || (b' '..=b'~').contains(&b))
}

/// Only fixed Rust text plus a service-verified canonical Work ID. No
/// renderer-provided title, label, prompt, HTML or confirmation flag.
pub(crate) fn native_confirm(
    window: &WebviewWindow,
    title: &'static str,
    question: &str,
    accept: &'static str,
) -> Result<bool, ()> {
    if !valid_question(question) {
        return Err(());
    }
    let text = question.to_owned();
    with_dashboard_dialog(window, move |parent| {
        show_confirmation(parent, title, &text, accept)
    })
}

#[cfg(target_os = "linux")]
fn show_confirmation(
    window: &WebviewWindow,
    title: &str,
    question: &str,
    accept: &str,
) -> Result<bool, ()> {
    use gtk::prelude::*;
    let parent = window.gtk_window().map_err(|_| ())?;
    let dialog = gtk::MessageDialog::new(
        Some(&parent),
        gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
        gtk::MessageType::Warning,
        gtk::ButtonsType::None,
        question,
    );
    dialog.set_title(title);
    dialog.add_button("Cancel", gtk::ResponseType::Cancel);
    dialog.add_button(accept, gtk::ResponseType::Accept);
    dialog.set_default_response(gtk::ResponseType::Cancel);
    let allowed = dialog.run() == gtk::ResponseType::Accept;
    dialog.close();
    Ok(allowed)
}

#[cfg(target_os = "macos")]
fn show_confirmation(
    window: &WebviewWindow,
    title: &str,
    question: &str,
    accept: &str,
) -> Result<bool, ()> {
    // The first AppKit button is the default. Match only the explicit
    // second custom button; closing the sheet never confirms an action.
    let choice = rfd::MessageDialog::new()
        .set_parent(window)
        .set_title(title)
        .set_description(question)
        .set_level(rfd::MessageLevel::Warning)
        .set_buttons(rfd::MessageButtons::OkCancelCustom(
            "Cancel".to_owned(),
            accept.to_owned(),
        ))
        .show();
    Ok(matches!(choice, rfd::MessageDialogResult::Custom(label) if label == accept))
}

#[cfg(all(
    windows,
    any(
        feature = "windows-local-setup",
        feature = "windows-primary-credential"
    )
))]
fn show_confirmation(
    window: &WebviewWindow,
    title: &str,
    question: &str,
    accept: &str,
) -> Result<bool, ()> {
    use windows_sys::Win32::UI::{
        Controls::{
            TASKDIALOG_BUTTON, TASKDIALOGCONFIG, TDCBF_CANCEL_BUTTON,
            TDF_ALLOW_DIALOG_CANCELLATION, TDF_POSITION_RELATIVE_TO_WINDOW, TaskDialogIndirect,
        },
        WindowsAndMessaging::IDCANCEL,
    };
    const ACCEPT: i32 = 101;
    let owner = window.hwnd().map_err(|_| ())?.0;
    if owner.is_null() {
        return Err(());
    }
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<_>>();
    let title = wide(title);
    let question = wide(question);
    let label = wide(accept);
    let action = TASKDIALOG_BUTTON {
        nButtonID: ACCEPT,
        pszButtonText: label.as_ptr(),
    };
    let config = TASKDIALOGCONFIG {
        cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: owner,
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_POSITION_RELATIVE_TO_WINDOW,
        dwCommonButtons: TDCBF_CANCEL_BUTTON,
        cButtons: 1,
        pButtons: &action,
        nDefaultButton: IDCANCEL,
        pszWindowTitle: title.as_ptr(),
        pszContent: question.as_ptr(),
        ..Default::default()
    };
    let mut button = 0;
    // SAFETY: all owned UTF-16 buffers, the button array and config outlive
    // this synchronous modal, on the same UI thread as the parent HWND.
    let code = unsafe {
        TaskDialogIndirect(
            &config,
            &mut button,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    match (code, button) {
        (0, ACCEPT) => Ok(true),
        (0, IDCANCEL) => Ok(false),
        _ => Err(()),
    }
}

// Windows builds without a native setup or credential owner have no
// common-controls dependency. Never fall back to a renderer prompt.
#[cfg(all(
    windows,
    not(any(
        feature = "windows-local-setup",
        feature = "windows-primary-credential"
    ))
))]
fn show_confirmation(_: &WebviewWindow, _: &str, _: &str, _: &str) -> Result<bool, ()> {
    Err(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn prompts_are_bounded_plain_native_text() {
        for enabled in [true, false] {
            assert!(valid_question(question(enabled)));
            assert!(valid_question(diagnostics_question(enabled)));
            assert!(diagnostics_question(enabled).contains("required usage reporting"));
        }
        assert!(valid_question(
            "Stop the task?\n\n12345678-1234-5678-9012-123456789012"
        ));
        assert!(valid_question(&"a".repeat(1024)));
        for text in [
            "",
            "   ",
            "invalid\0text",
            "one\rtwo",
            "one\u{202e}two",
            "\x1b[31m",
            &"a".repeat(1025),
        ] {
            assert!(!valid_question(text));
        }
    }

    #[test]
    fn refuses_noop_missing_or_stale_and_never_saves_after_cancel() {
        use DashboardSave::*;
        for old in [false, true] {
            for (observed, error) in [(None, Unavailable), (Some(!old), Conflict)] {
                assert_eq!(
                    confirmed_change(old, !old, || observed, || panic!(), || panic!()),
                    error
                );
            }
            assert_eq!(
                confirmed_change(old, old, || panic!(), || panic!(), || panic!()),
                Invalid
            );
            for (answer, expected) in [(Ok(false), Cancelled), (Err(()), Unavailable)] {
                assert_eq!(
                    confirmed_change(old, !old, || Some(old), || answer, || panic!()),
                    expected
                );
            }
        }
    }

    #[test]
    fn rechecks_after_native_consent_and_never_masks_a_writer_conflict() {
        use DashboardSave::*;
        for old in [false, true] {
            for (after, expected) in [(None, Unavailable), (Some(!old), Conflict)] {
                let saved = Cell::new(Some(old));
                assert_eq!(
                    confirmed_change(
                        old,
                        !old,
                        || saved.get(),
                        || {
                            saved.set(after);
                            Ok(true)
                        },
                        || panic!()
                    ),
                    expected
                );
            }
            for outcome in [Saved, Conflict, Unconfirmed, Busy, Unavailable] {
                let asked = Cell::new(false);
                let writes = Cell::new(0);
                assert_eq!(
                    confirmed_change(
                        old,
                        !old,
                        || Some(old),
                        || {
                            asked.set(true);
                            Ok(true)
                        },
                        || {
                            assert!(asked.get());
                            writes.set(writes.get() + 1);
                            outcome
                        }
                    ),
                    outcome
                );
                assert_eq!(writes.get(), 1);
            }
        }
    }
}
