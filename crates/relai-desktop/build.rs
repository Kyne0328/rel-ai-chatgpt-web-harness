// App commands are permissioned explicitly; no Tauri core/plugin API grants.
fn main() {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "desktop_device_policy",
            "desktop_browser_status",
            "desktop_running_commands",
            "desktop_tool_catalog",
            "desktop_projects_summary",
            "desktop_open_project_folder",
            "desktop_projects_change",
            "desktop_privacy_status",
            "desktop_installed_extensions",
            "desktop_set_project_access",
            "desktop_set_diagnostic_telemetry",
            "desktop_git_status",
            "desktop_activity_history",
            "desktop_monthly_analytics",
            "desktop_task_history",
            "desktop_task_control",
            "desktop_task_changes",
            "desktop_check_appimage_updates",
            "desktop_check_windows_nsis_updates",
            "desktop_connection_service_status",
            "desktop_start_local_service",
            "desktop_stop_local_service",
        ]),
    ))
    .expect("could not build native Rel.AI dashboard");
}
