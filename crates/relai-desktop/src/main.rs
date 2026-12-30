#![cfg_attr(
    all(windows, not(debug_assertions), not(feature = "desktop-smoke")),
    windows_subsystem = "windows"
)]

#[cfg(any(
    all(
        target_os = "linux",
        target_arch = "x86_64",
        feature = "linux-appimage"
    ),
    all(
        windows,
        target_arch = "x86_64",
        feature = "windows-nsis-release-check",
        not(feature = "windows-portable-restart")
    )
))]
mod appimage_release_check;
#[cfg(all(target_os = "linux", feature = "linux-appimage"))]
mod appimage_update;
#[cfg(all(windows, feature = "desktop-smoke"))]
mod credential_fixture;
mod git_status;
#[cfg(all(windows, feature = "windows-portable-restart"))]
mod portable_restart;
#[cfg(all(windows, feature = "windows-primary-credential"))]
mod primary_settings;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
mod project_access;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
mod projects;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
mod task_control;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
mod service_runtime;
#[cfg(any(windows, target_os = "linux"))]
mod single_instance;
#[cfg(all(feature = "desktop-lifecycle-smoke", any(windows, target_os = "linux")))]
mod single_instance_smoke;
#[cfg(feature = "desktop-smoke")]
mod smoke;
mod window_placement;
#[cfg(all(windows, feature = "windows-local-setup"))]
mod windows_local_setup;
#[cfg(all(
    windows,
    target_arch = "x86_64",
    feature = "windows-nsis-release-check",
    not(feature = "windows-portable-restart")
))]
mod windows_nsis_release;

use git_status::GitStatus;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
use relai_mcp::desktop_service::ServiceState;
#[cfg(any(unix, windows))]
use relai_mcp::embedded::EmbeddedBackend;
use relai_mcp::embedded::{PrivacyStatus, ProjectFolderResult, ProjectSummary};
use serde::Serialize;
use std::sync::{Arc, Mutex};
use tauri::webview::{NewWindowResponse, PermissionResponse};
use tauri::{Manager, State, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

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
    reading: Arc<Mutex<()>>,
    #[cfg(any(unix, windows))]
    embedded: Arc<EmbeddedBackend>,
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    service: Arc<service_runtime::NativeServiceOwner>,
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    service_resources: Option<service_runtime::ServiceResources>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
enum NativeConnectionServiceStatus {
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    Starting,
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    Running,
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    Stopped,
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    Unavailable,
    Unsupported,
}

impl NativeConnectionServiceStatus {
    fn read(backend: &Backend) -> Self {
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        {
            if backend.service_resources.is_none() {
                return Self::Unsupported;
            }
            match backend.service.status().state {
                ServiceState::Starting => Self::Starting,
                ServiceState::Running => Self::Running,
                ServiceState::Stopped => Self::Stopped,
                ServiceState::Unavailable => Self::Unavailable,
            }
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = backend;
            Self::Unsupported
        }
    }
}

impl Backend {
    fn close(&self) -> bool {
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        let clean = {
            let stopped = self.service.close();
            let clean = stopped.clean
                && !stopped.forced
                && !stopped.orphaned
                && !stopped.signaled
                && stopped.exit_code.is_none_or(|code| code == 0)
                && self.service.status().state == ServiceState::Stopped;
            if !clean {
                eprintln!("[relai-desktop] native HTTP service shutdown was not clean");
            }
            clean
        };
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        let clean = false;
        #[cfg(any(unix, windows))]
        self.embedded.close();
        clean
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[tauri::command]
async fn desktop_activity_history(
    window: WebviewWindow,
    backend: State<'_, Backend>,
) -> Result<relai_mcp::desktop_service::RecentActivity, ()> {
    if window.label() != DASHBOARD || !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    let resources = backend.service_resources.clone().ok_or(())?;
    let owner = Arc::clone(&backend.service);
    let page = tauri::async_runtime::spawn_blocking(move || owner.recent_activity(&resources))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    if !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    Ok(page)
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[tauri::command]
async fn desktop_monthly_analytics(
    window: WebviewWindow,
    backend: State<'_, Backend>,
    month: String,
) -> Result<relai_mcp::desktop_service::MonthlyAnalytics, ()> {
    if window.label() != DASHBOARD || !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    let resources = backend.service_resources.clone().ok_or(())?;
    let owner = Arc::clone(&backend.service);
    let totals = tauri::async_runtime::spawn_blocking(move || owner.monthly_analytics(&resources, &month))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    if !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    Ok(totals)
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[tauri::command]
async fn desktop_task_history(
    window: WebviewWindow,
    backend: State<'_, Backend>,
    cursor: Option<relai_mcp::desktop_service::TaskCursor>,
) -> Result<relai_mcp::desktop_service::TaskPage, ()> {
    if window.label() != DASHBOARD || !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    let resources = backend.service_resources.clone().ok_or(())?;
    let owner = Arc::clone(&backend.service);
    let page = tauri::async_runtime::spawn_blocking(move || owner.task_history(&resources, cursor))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    if !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    Ok(page)
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[tauri::command]
async fn desktop_device_policy(
    window: WebviewWindow,
    backend: State<'_, Backend>,
) -> Result<relai_mcp::desktop_service::DevicePolicy, ()> {
    if window.label() != DASHBOARD || !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    let resources = backend.service_resources.clone().ok_or(())?;
    let owner = Arc::clone(&backend.service);
    let policy = tauri::async_runtime::spawn_blocking(move || owner.device_policy(&resources))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    if !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    Ok(policy)
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[tauri::command]
async fn desktop_browser_status(
    window: WebviewWindow,
    backend: State<'_, Backend>,
    alias: String,
) -> Result<relai_mcp::desktop_service::BrowserStatus, ()> {
    if window.label() != DASHBOARD || !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    let resources = backend.service_resources.clone().ok_or(())?;
    let owner = Arc::clone(&backend.service);
    let status =
        tauri::async_runtime::spawn_blocking(move || owner.browser_status(&resources, &alias))
            .await
            .map_err(|_| ())?
            .map_err(|_| ())?;
    if !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    Ok(status)
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[tauri::command]
async fn desktop_running_commands(
    window: WebviewWindow,
    backend: State<'_, Backend>,
    alias: String,
) -> Result<relai_mcp::desktop_service::RunningCommands, ()> {
    if window.label() != DASHBOARD || !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    let resources = backend.service_resources.clone().ok_or(())?;
    let owner = Arc::clone(&backend.service);
    let status =
        tauri::async_runtime::spawn_blocking(move || owner.running_commands(&resources, &alias))
            .await
            .map_err(|_| ())?
            .map_err(|_| ())?;
    if !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    Ok(status)
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[tauri::command]
async fn desktop_task_changes(
    window: WebviewWindow,
    backend: State<'_, Backend>,
    request: relai_mcp::desktop_service::TaskChangesRequest,
) -> Result<relai_mcp::desktop_service::TaskChanges, ()> {
    if window.label() != DASHBOARD || !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    let resources = backend.service_resources.clone().ok_or(())?;
    let owner = Arc::clone(&backend.service);
    let changes = tauri::async_runtime::spawn_blocking(move || owner.task_changes(&resources, request))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    if !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    Ok(changes)
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[tauri::command]
async fn desktop_tool_catalog(
    window: WebviewWindow,
    backend: State<'_, Backend>,
) -> Result<Vec<relai_mcp::desktop_service::CatalogTool>, ()> {
    if window.label() != DASHBOARD || !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    let resources = backend.service_resources.clone().ok_or(())?;
    let owner = Arc::clone(&backend.service);
    let catalog = tauri::async_runtime::spawn_blocking(move || owner.tool_catalog(&resources))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    if !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    Ok(catalog)
}

#[tauri::command]
async fn desktop_projects_summary(
    window: WebviewWindow,
    backend: State<'_, Backend>,
) -> Result<ProjectSummary, ()> {
    if window.label() != DASHBOARD || !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    #[cfg(any(unix, windows))]
    let embedded = Arc::clone(&backend.embedded);
    let busy = Arc::clone(&backend.reading);
    tauri::async_runtime::spawn_blocking(move || {
        let _reading = busy.try_lock().map_err(|_| ())?;
        #[cfg(any(unix, windows))]
        return Ok(embedded.project_summary());
        #[cfg(not(any(unix, windows)))]
        Ok(ProjectSummary::unsupported())
    })
    .await
    .map_err(|_| ())?
}

#[tauri::command]
async fn desktop_open_project_folder(
    window: WebviewWindow,
    backend: State<'_, Backend>,
    alias: String,
) -> Result<ProjectFolderResult, ()> {
    // The renderer selects only an existing configured alias, never a path,
    // command, transport or filesystem grant.
    if window.label() != DASHBOARD
        || !window.url().is_ok_and(|u| dashboard_document(&u))
        || alias.is_empty()
        || alias.len() > 80
        || !alias
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        || matches!(alias.as_str(), "." | "..")
    {
        return Err(());
    }
    #[cfg(any(unix, windows))]
    {
        let embedded = Arc::clone(&backend.embedded);
        let busy = Arc::clone(&backend.reading);
        tauri::async_runtime::spawn_blocking(move || {
            let _reading = busy.try_lock().map_err(|_| ())?;
            let result = embedded.open_project_folder(&alias);
            #[cfg(target_os = "macos")]
            if result == ProjectFolderResult::Opened {
                eprintln!("[relai-desktop] configured project folder accepted");
            }
            Ok(result)
        })
        .await
        .map_err(|_| ())?
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = backend;
        Ok(ProjectFolderResult::unsupported())
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[tauri::command]
async fn desktop_installed_extensions(
    window: WebviewWindow,
    backend: State<'_, Backend>,
) -> Result<Vec<relai_mcp::desktop_service::InstalledExtension>, ()> {
    if window.label() != DASHBOARD || !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    let resources = backend.service_resources.clone().ok_or(())?;
    let owner = Arc::clone(&backend.service);
    let rows = tauri::async_runtime::spawn_blocking(move || owner.installed_extensions(&resources))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    if !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    Ok(rows)
}

#[tauri::command]
async fn desktop_privacy_status(
    window: WebviewWindow,
    backend: State<'_, Backend>,
) -> Result<PrivacyStatus, ()> {
    if window.label() != DASHBOARD || !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    #[cfg(any(unix, windows))]
    let embedded = Arc::clone(&backend.embedded);
    let busy = Arc::clone(&backend.reading);
    tauri::async_runtime::spawn_blocking(move || {
        let _reading = busy.try_lock().map_err(|_| ())?;
        #[cfg(any(unix, windows))]
        return Ok(embedded.privacy_status());
        #[cfg(not(any(unix, windows)))]
        Ok(PrivacyStatus::Unsupported)
    })
    .await
    .map_err(|_| ())?
}

#[tauri::command]
async fn desktop_git_status(window: WebviewWindow) -> Result<GitStatus, ()> {
    if window.label() != DASHBOARD || !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    // The canonical probe owns both the process slot and closed execution
    // policy. Neither this boundary nor the renderer supplies any inputs.
    tauri::async_runtime::spawn_blocking(GitStatus::read)
        .await
        .map_err(|_| ())
}

#[tauri::command]
async fn desktop_check_appimage_updates(window: WebviewWindow) -> Result<serde_json::Value, ()> {
    if window.label() != DASHBOARD || !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        feature = "linux-appimage"
    ))]
    {
        if service_runtime::installed_resource_root().is_err() {
            return Err(());
        }
        let result = tauri::async_runtime::spawn_blocking(|| {
            appimage_release_check::check(appimage_release_check::Role::AppImage)
        })
        .await
        .map_err(|_| ())?;
        if !window.url().is_ok_and(|u| dashboard_document(&u)) {
            return Err(());
        }
        Ok(result)
    }
    #[cfg(not(all(
        target_os = "linux",
        target_arch = "x86_64",
        feature = "linux-appimage"
    )))]
    Err(())
}

#[tauri::command]
async fn desktop_check_windows_nsis_updates(
    window: WebviewWindow,
) -> Result<serde_json::Value, ()> {
    if window.label() != DASHBOARD || !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    #[cfg(all(
        windows,
        target_arch = "x86_64",
        feature = "windows-nsis-release-check",
        not(feature = "windows-portable-restart")
    ))]
    {
        let checked = tauri::async_runtime::spawn_blocking(|| {
            windows_nsis_release::with_installed_role(|| {
                appimage_release_check::check(appimage_release_check::Role::WindowsNsis)
            })
        })
        .await
        .map_err(|_| ())??;
        if !window.url().is_ok_and(|u| dashboard_document(&u)) {
            return Err(());
        }
        Ok(checked)
    }
    #[cfg(not(all(
        windows,
        target_arch = "x86_64",
        feature = "windows-nsis-release-check",
        not(feature = "windows-portable-restart")
    )))]
    Err(())
}

#[tauri::command]
fn desktop_connection_service_status(
    window: WebviewWindow,
    backend: State<'_, Backend>,
) -> Result<NativeConnectionServiceStatus, ()> {
    if window.label() != DASHBOARD || !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err(());
    }
    // Only the native owner may report this redacted state. The listener port,
    // bearer credential, and service URL never cross this boundary.
    Ok(NativeConnectionServiceStatus::read(&backend))
}

#[tauri::command]
async fn desktop_start_local_service(
    window: WebviewWindow,
    backend: State<'_, Backend>,
) -> Result<NativeConnectionServiceStatus, String> {
    if window.label() != DASHBOARD || !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err("Native local service request was rejected.".into());
    }
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    {
        let service = Arc::clone(&backend.service);
        let resources = backend
            .service_resources
            .clone()
            .ok_or_else(|| "Native local service is unavailable in this build.".to_owned())?;
        tauri::async_runtime::spawn_blocking(move || {
            let status = service.start_local(&resources)?;
            if status.state == ServiceState::Running {
                Ok(NativeConnectionServiceStatus::Running)
            } else {
                Err("Native local service did not start cleanly.".into())
            }
        })
        .await
        .map_err(|_| "Native local service start was interrupted.".to_owned())?
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = backend;
        Err("Native local service is unavailable on this platform.".into())
    }
}

#[tauri::command]
async fn desktop_stop_local_service(
    window: WebviewWindow,
    backend: State<'_, Backend>,
) -> Result<NativeConnectionServiceStatus, String> {
    if window.label() != DASHBOARD || !window.url().is_ok_and(|u| dashboard_document(&u)) {
        return Err("Native local service request was rejected.".into());
    }
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    {
        let service = Arc::clone(&backend.service);
        tauri::async_runtime::spawn_blocking(move || {
            service.stop_local()?;
            Ok(NativeConnectionServiceStatus::Stopped)
        })
        .await
        .map_err(|_| "Native local service stop was interrupted.".to_owned())?
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = backend;
        Err("Native local service is unavailable on this platform.".into())
    }
}

#[cfg(all(target_os = "linux", feature = "linux-appimage"))]
fn report_appimage_startup_failure(stage: &'static str) {
    eprintln!("RELAI_APPIMAGE_STARTUP_FAILURE_STAGE={stage}");
}

#[cfg(not(all(target_os = "linux", feature = "linux-appimage")))]
fn report_appimage_startup_failure(_stage: &'static str) {}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(all(target_os = "linux", feature = "linux-appimage"))]
    appimage_update::restrict_inheritance();
    let builder = tauri::Builder::default();
    #[cfg(any(windows, target_os = "linux"))]
    let builder = builder.plugin(single_instance::plugin());

    let context = tauri::generate_context!();
    // Both smoke binaries use a distinct single-instance identity, so running
    // a test never focuses or suppresses a normal installed application.
    #[cfg(all(feature = "desktop-smoke", any(windows, target_os = "linux")))]
    let context = single_instance::smoke_context(context);

    builder
        .invoke_handler(tauri::generate_handler![
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            desktop_device_policy,
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            desktop_browser_status,
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            desktop_running_commands,
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            desktop_tool_catalog,
            desktop_projects_summary,
            desktop_open_project_folder,
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            projects::desktop_projects_change,
            desktop_privacy_status,
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            desktop_installed_extensions,
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            project_access::desktop_set_project_access,
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            project_access::desktop_set_diagnostic_telemetry,
            desktop_git_status,
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            desktop_activity_history,
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            desktop_monthly_analytics,
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            desktop_task_history,
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            task_control::desktop_task_control,
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            desktop_task_changes,
            desktop_check_appimage_updates,
            desktop_check_windows_nsis_updates,
            desktop_connection_service_status,
            desktop_start_local_service,
            desktop_stop_local_service
        ])
        .setup(|app| {
            // Plugins initialize before setup. A duplicate launch must not
            // create a WebView/user profile or inspect/initialize configuration.
            #[cfg(feature = "desktop-smoke")]
            let _smoke_home = smoke::fixture_home()?;
            #[cfg(all(any(unix, windows), feature = "desktop-smoke"))]
            let source = relai_config_domain::ConfigLocation::from_parts(
                _smoke_home.clone(),
                _smoke_home.clone(),
                None,
                None,
            )
            .ok();
            #[cfg(all(any(unix, windows), not(feature = "desktop-smoke")))]
            let source = relai_config_domain::ConfigLocation::from_process().ok();

            #[cfg(all(windows, feature = "windows-portable-restart"))]
            let mut portable = portable_restart::claim(source.as_ref())?;
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            let service = Arc::new(service_runtime::NativeServiceOwner::new());
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            let mut service_resources = None;
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            if let Some(source) = source.as_ref() {
                let require_installed_service =
                    !cfg!(debug_assertions) && !cfg!(feature = "desktop-smoke");
                if require_installed_service {
                    #[cfg(target_os = "linux")]
                    let resource_root = service_runtime::installed_resource_root()
                        .map_err(std::io::Error::other)
                        .inspect_err(|_| report_appimage_startup_failure("resource-root"))?;
                    #[cfg(windows)]
                    let resource_root = service_runtime::windows_installed_resource_root()
                        .map_err(std::io::Error::other)?;
                    #[cfg(target_os = "macos")]
                    let resource_root = service_runtime::macos_installed_resource_root()
                        .map_err(std::io::Error::other)?;
                    #[cfg(all(target_os = "linux", feature = "linux-appimage"))]
                    if let Ok(image) = appimage_update::RunningImage::capture(&resource_root)
                        && app.manage(image)
                    {
                        eprintln!("RELAI_NATIVE_APPIMAGE_SOURCE=held-at-start");
                    }
                    let resources = service_runtime::ServiceResources::from_package(
                        &resource_root,
                        source,
                    )
                    .map_err(std::io::Error::other)
                    .inspect_err(|_| report_appimage_startup_failure("package-verification"))?
                    .ok_or_else(|| {
                        report_appimage_startup_failure("package-verification");
                        std::io::Error::other("native HTTP service package payload is unavailable")
                    })?;
                    #[cfg(any(
                        target_os = "linux",
                        target_os = "macos",
                        all(windows, feature = "windows-local-setup")
                    ))]
                    {
                        service_resources = Some(resources.clone());
                    }
                    #[cfg(target_os = "linux")]
                    let configured = resources
                        .authentication_configured()
                        .map_err(std::io::Error::other)?;
                    #[cfg(any(windows, target_os = "macos"))]
                    let configured = resources
                        .reusable_authentication_configured()
                        .map_err(std::io::Error::other)?;
                    if configured {
                        #[cfg(windows)]
                        {
                            service_resources = Some(resources.clone());
                        }
                        service
                            .start(resources)
                            .map_err(std::io::Error::other)
                            .inspect_err(|_| report_appimage_startup_failure("owned-service-start"))?;
                    } else {
                        eprintln!(
                            "[relai-desktop] native HTTP service is unconfigured; local service remains stopped"
                        );
                    }
                }
            }

            #[cfg(all(windows, feature = "windows-portable-restart"))]
            if let Some(peer) = portable.as_mut() {
                peer.finish_startup(service.status().state == ServiceState::Running)
                    .inspect_err(|_| {
                        let _ = service.close();
                    })?;
            }
            #[cfg(all(windows, feature = "windows-primary-credential"))]
            let credential_profile = source.as_ref().and_then(primary_settings::profile);
            // Adopt the selected source once, before any dashboard invocation.
            // Failure leaves every read unavailable; never retry from ambient state.
            app.manage(Backend {
                reading: Arc::default(),
                #[cfg(any(unix, windows))]
                embedded: Arc::new(EmbeddedBackend::start(source)),
                #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
                service,
                #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
                service_resources,
            });
            #[cfg(feature = "desktop-smoke")]
            let profile = Some(_smoke_home.join("desktop-profile"));
            #[cfg(not(feature = "desktop-smoke"))]
            let profile = app.path().app_config_dir().ok();
            let (window_session, placement) = window_placement::Session::start(app, profile);
            app.manage(window_session);
            let (min_width, min_height) = relai_window_placement::Surface::Native.resize_floor();
            let windows_nsis_updates = {
                #[cfg(all(windows, target_arch = "x86_64", feature = "windows-nsis-release-check", not(feature = "windows-portable-restart")))]
                { windows_nsis_release::with_installed_role(|| ()).is_ok() }
                #[cfg(not(all(windows, target_arch = "x86_64", feature = "windows-nsis-release-check", not(feature = "windows-portable-restart"))))]
                { false }
            };
            let window = WebviewWindowBuilder::new(
                app,
                DASHBOARD,
                WebviewUrl::App("index.html?surface=desktop".into()),
            )
            .title("Rel.AI MCP")
            .position(placement.x, placement.y)
            .inner_size(placement.width, placement.height)
            .min_inner_size(min_width.min(placement.width), min_height.min(placement.height))
            .prevent_overflow()
            .disable_drag_drop_handler()
            .devtools(false)
            .on_navigation(dashboard_document)
            .on_new_window(|_, _| NewWindowResponse::Deny)
            .on_download(|_, _| false)
            .on_permission_request(|_, _| PermissionResponse::Deny)
            .initialization_script(format!(
                "({})({}, {}, {});",
                include_str!("bridge.js"),
                cfg!(all(target_os = "linux", target_arch = "x86_64", feature = "linux-appimage")),
                windows_nsis_updates,
                serde_json::json!({
                    "version": env!("CARGO_PKG_VERSION"),
                    "platform": std::env::consts::OS,
                    "arch": std::env::consts::ARCH,
                    "primaryKeyMenu": cfg!(all(windows, feature = "windows-primary-credential")),
                }),
            ));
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
            let window = window.build().inspect_err(|_| {
                app.state::<Backend>().close();
                report_appimage_startup_failure("window-build");
            })?;
            #[cfg(all(windows, feature = "windows-primary-credential"))]
            primary_settings::attach(app, &window, credential_profile).inspect_err(|_| {
                app.state::<Backend>().close();
            })?;
            #[cfg(all(windows, feature = "windows-portable-restart"))]
            if let Some(peer) = portable {
                portable_restart::attach(app, &window, peer)?;
            }
            let app_handle = app.handle().clone();
            window.on_window_event(move |event| {
                if matches!(
                    event,
                    WindowEvent::Moved(_) | WindowEvent::Resized(_) | WindowEvent::CloseRequested { .. }
                ) && let Some(win) = app_handle.get_webview_window(DASHBOARD)
                {
                    app_handle.state::<window_placement::Session>().observe(&win);
                }
                if matches!(event, WindowEvent::Destroyed) {
                    app_handle.exit(0);
                }
            });
            Ok(())
        })
        .build(context)?
        .run(|app, event| {
            // This is the final exit, not a cancellable close request. Stop
            // admitting catalog reads and drain in-flight work before Tauri
            // tears down its runtime, including on an application-level quit.
            if matches!(event, tauri::RunEvent::Exit)
                && let Some(session) = app.try_state::<window_placement::Session>()
            {
                session.finish();
            }
            if matches!(event, tauri::RunEvent::Exit)
                && let Some(backend) = app.try_state::<Backend>()
            {
                let _clean = backend.close();
                #[cfg(all(target_os = "linux", feature = "linux-appimage"))]
                if let Some(image) = app.try_state::<appimage_update::RunningImage>()
                    && image.finish_once(_clean).is_ok()
                {
                    eprintln!("RELAI_NATIVE_APPIMAGE_SOURCE=held-bytes-after-clean-drain");
                }
            }
        });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn unpackaged_host_does_not_offer_local_setup() {
        let backend = Backend {
            reading: Arc::default(),
            embedded: Arc::new(EmbeddedBackend::start(None)),
            service: Arc::new(service_runtime::NativeServiceOwner::new()),
            service_resources: None,
        };
        assert_eq!(
            NativeConnectionServiceStatus::read(&backend),
            NativeConnectionServiceStatus::Unsupported
        );
    }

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
