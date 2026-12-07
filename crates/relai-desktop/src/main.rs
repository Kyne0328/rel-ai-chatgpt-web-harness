#![cfg_attr(
    all(windows, not(debug_assertions), not(feature = "desktop-smoke")),
    windows_subsystem = "windows"
)]

mod config_health;
#[cfg(feature = "desktop-smoke")]
mod smoke;

use config_health::{ConfigHealth, ConfigSource};
use std::sync::{Arc, Mutex};
use tauri::webview::{NewWindowResponse, PermissionResponse};
use tauri::{State, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

const DASHBOARD: &str = "dashboard";

fn dashboard_document(url: &Url) -> bool {
    #[cfg(windows)]
    let trusted_origin = url.scheme() == "http" && url.host_str() == Some("tauri.localhost");
    #[cfg(not(windows))]
    let trusted_origin = url.scheme() == "tauri" && url.host_str() == Some("localhost");
    trusted_origin
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(url.path(), "/" | "/index.html")
}

struct Backend {
    source: Arc<ConfigSource>,
    reading: Arc<Mutex<()>>,
}

#[tauri::command]
async fn desktop_config_health(
    window: WebviewWindow,
    backend: State<'_, Backend>,
) -> Result<ConfigHealth, ()> {
    // ACL also restricts the command to this local window; never accept a scope,
    // workspace, path, operation name, or configuration from the renderer.
    if window.label() != DASHBOARD || !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    let source = Arc::clone(&backend.source);
    let busy = Arc::clone(&backend.reading);
    tauri::async_runtime::spawn_blocking(move || {
        let _reading = busy.try_lock().map_err(|_| ())?;
        Ok(source.read())
    })
    .await
    .map_err(|_| ())?
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(feature = "desktop-smoke")]
    let (source, _smoke_home) = smoke::fixture_source()?;
    #[cfg(not(feature = "desktop-smoke"))]
    let source = ConfigSource::current();

    tauri::Builder::default()
        .manage(Backend {
            source: Arc::new(source),
            reading: Arc::default(),
        })
        .invoke_handler(tauri::generate_handler![desktop_config_health])
        .setup(move |app| {
            let window = WebviewWindowBuilder::new(
                app,
                DASHBOARD,
                WebviewUrl::App("index.html?surface=desktop".into()),
            )
            .title("Rel.AI MCP")
            .inner_size(1200., 800.)
            .min_inner_size(480., 400.)
            .prevent_overflow()
            .disable_drag_drop_handler()
            .devtools(false)
            .on_navigation(dashboard_document)
            .on_new_window(|_, _| NewWindowResponse::Deny)
            .on_download(|_, _| false)
            .on_permission_request(|_, _| PermissionResponse::Deny)
            .initialization_script(include_str!("bridge.js"));
            // Tauri otherwise uses a Windows Known Folder or Linux app-data dir;
            // do not touch the real WebView profile even for an isolated config.
            #[cfg(all(feature = "desktop-smoke", any(windows, target_os = "linux")))]
            let window = window.data_directory(_smoke_home.join("webview"));
            #[cfg(all(feature = "desktop-smoke", not(windows)))]
            let window = window.incognito(true);
            #[cfg(feature = "desktop-smoke")]
            let window = window
                .initialization_script(include_str!("smoke.js"))
                .on_document_title_changed(smoke::on_title);
            let window = window.build()?;
            let app_handle = app.handle().clone();
            window.on_window_event(move |event| {
                // No hidden server, native child, listener or tray process owns the app.
                if matches!(event, WindowEvent::Destroyed) {
                    app_handle.exit(0);
                }
            });
            Ok(())
        })
        .run(tauri::generate_context!())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuses_untrusted_documents() {
        #[cfg(windows)]
        let base = "http://tauri.localhost";
        #[cfg(not(windows))]
        let base = "tauri://localhost";
        assert!(dashboard_document(
            &Url::parse(&format!("{base}/index.html?surface=desktop#workspaces")).unwrap()
        ));
        for candidate in [
            "file:///index.html",
            "https://example.org/index.html",
            "data:text/html,body",
            &format!("{base}:8112/index.html"),
            &format!("{base}/public/dashboard-app.js"),
        ] {
            assert!(
                !dashboard_document(&Url::parse(candidate).unwrap()),
                "{candidate}"
            );
        }
    }
}
