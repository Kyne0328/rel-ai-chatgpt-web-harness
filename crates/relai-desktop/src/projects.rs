//! Only the trusted top-level local dashboard may request an edit. Path
//! selection belongs to the OS dialog, never to a WebView input or a URL.
use super::{Backend, DASHBOARD, dashboard_document};
use relai_mcp::desktop_service::{DashboardSave, ProjectChange};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tauri::{State, WebviewWindow};

fn trusted(window: &WebviewWindow) -> bool {
    window.label() == DASHBOARD && window.url().is_ok_and(|url| dashboard_document(&url))
}

#[tauri::command]
pub(crate) async fn desktop_projects_change(
    window: WebviewWindow,
    backend: State<'_, Backend>,
    request: ProjectChange,
) -> Result<DashboardSave, ()> {
    if !trusted(&window) {
        return Err(());
    }
    let Some(resources) = backend.service_resources.clone() else {
        return Ok(DashboardSave::Unavailable);
    };
    let owner = Arc::clone(&backend.service);
    tauri::async_runtime::spawn_blocking(move || {
        // Separate from the owner's service gate: Stop and application
        // shutdown must not have to wait for a user to finish the chooser.
        static EDITING: Mutex<()> = Mutex::new(());
        let Ok(_guard) = EDITING.try_lock() else {
            return DashboardSave::Busy;
        };
        let prepared = match owner.prepare_project(&resources, request) {
            Ok(prepared) => prepared,
            Err(state) => return state,
        };
        let folder = if let Some(title) = prepared.picker_title() {
            if !trusted(&window) {
                return DashboardSave::Unavailable;
            }
            match super::project_access::with_dashboard_dialog(&window, move |parent| {
                select_folder(parent, &title)
            }) {
                Ok(Some(folder)) => Some(folder),
                Ok(None) => return DashboardSave::Cancelled,
                Err(_) => return DashboardSave::Unavailable,
            }
        } else {
            None
        };
        if !trusted(&window) {
            return DashboardSave::Unavailable;
        }
        owner.save_project(&resources, prepared, folder)
    })
    .await
    .map_err(|_| ())
}

#[cfg(target_os = "linux")]
fn select_folder(window: &WebviewWindow, title: &str) -> Result<Option<PathBuf>, ()> {
    use gtk::prelude::*;
    // with_dashboard_dialog owns the GTK main thread, focus and parent checks.
    let parent = window.gtk_window().map_err(|_| ())?;
    let dialog = gtk::FileChooserNative::new(
        Some(title),
        Some(&parent),
        gtk::FileChooserAction::SelectFolder,
        Some("Use this folder"),
        Some("Cancel"),
    );
    dialog.set_local_only(true);
    dialog.set_create_folders(false);
    dialog.set_modal(true);
    Ok(if dialog.run() == gtk::ResponseType::Accept {
        dialog.filename()
    } else {
        None
    })
}

#[cfg(any(windows, target_os = "macos"))]
fn select_folder(window: &WebviewWindow, title: &str) -> Result<Option<PathBuf>, ()> {
    Ok(rfd::FileDialog::new()
        .set_parent(window)
        .set_title(title)
        .pick_folder())
}
