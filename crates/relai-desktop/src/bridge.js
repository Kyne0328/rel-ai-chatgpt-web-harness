(appImageUpdates, windowsNsisUpdates, build) => {
  if (window !== window.top) return;
  const { protocol, hostname, port, username, password, pathname } = location;
  if (!((protocol === 'tauri:' && hostname === 'localhost') ||
        (protocol === 'http:' && hostname === 'tauri.localhost')) ||
      port || username || password || !['/', '/index.html'].includes(pathname)) return;
  Object.defineProperty(window, 'relaiNative', {
    value: Object.freeze({
      // Compile-time labels only. The primary key stays in the native menu;
      // no credential command, profile path or account state is exposed.
      desktopInfo: Object.freeze({
        version: typeof build?.version === 'string' && build.version.length <= 64 &&
          /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/.test(build.version) ? build.version : null,
        platform: ['windows', 'macos', 'linux'].includes(build?.platform) ? build.platform : null,
        arch: ['x86_64', 'aarch64'].includes(build?.arch) ? build.arch : null,
        primaryKeyMenu: build?.platform === 'windows' && build.primaryKeyMenu === true
      }),
      readDevicePolicy() { return window.__TAURI_INTERNALS__.invoke('desktop_device_policy'); },
      readBrowserStatus(alias) { return window.__TAURI_INTERNALS__.invoke('desktop_browser_status', { alias }); },
      readRunningCommands(alias) { return window.__TAURI_INTERNALS__.invoke('desktop_running_commands', { alias }); },
      readToolCatalog() { return window.__TAURI_INTERNALS__.invoke('desktop_tool_catalog'); },
      readProjectsSummary() { return window.__TAURI_INTERNALS__.invoke('desktop_projects_summary'); },
      openProjectFolder(alias) { return window.__TAURI_INTERNALS__.invoke('desktop_open_project_folder', { alias }); },
      changeProject(request) { return window.__TAURI_INTERNALS__.invoke('desktop_projects_change', { request }); },
      readInstalledExtensions() { return window.__TAURI_INTERNALS__.invoke('desktop_installed_extensions'); },
      readPrivacyStatus() { return window.__TAURI_INTERNALS__.invoke('desktop_privacy_status'); },
      setDiagnosticTelemetry(expected, enabled) {
        if (typeof expected !== 'boolean' || typeof enabled !== 'boolean' || expected === enabled) {
          return Promise.reject(new Error('Invalid diagnostic telemetry change.'));
        }
        return window.__TAURI_INTERNALS__.invoke('desktop_set_diagnostic_telemetry', { expected, enabled });
      },
      setProjectAccess(expected, enabled) {
        if (typeof expected !== 'boolean' || typeof enabled !== 'boolean' || expected === enabled) {
          return Promise.reject(new Error('Invalid file access change.'));
        }
        return window.__TAURI_INTERNALS__.invoke('desktop_set_project_access', { expected, enabled });
      },
      ...(appImageUpdates ? {
        checkAppImageUpdates() { return window.__TAURI_INTERNALS__.invoke('desktop_check_appimage_updates'); }
      } : {}),
      ...(windowsNsisUpdates ? {
        checkWindowsNsisUpdates() { return window.__TAURI_INTERNALS__.invoke('desktop_check_windows_nsis_updates'); }
      } : {}),
      readRecentActivity() { return window.__TAURI_INTERNALS__.invoke('desktop_activity_history'); },
      readMonthlyAnalytics(month) { return window.__TAURI_INTERNALS__.invoke('desktop_monthly_analytics', { month }); },
      readTaskHistory(cursor = null) { return window.__TAURI_INTERNALS__.invoke('desktop_task_history', { cursor }); },
      controlTask(request) { return window.__TAURI_INTERNALS__.invoke('desktop_task_control', { request }); },
      readTaskChanges(request) { return window.__TAURI_INTERNALS__.invoke('desktop_task_changes', { request }); },
      readGitStatus() { return window.__TAURI_INTERNALS__.invoke('desktop_git_status'); },
      readConnectionServiceStatus() { return window.__TAURI_INTERNALS__.invoke('desktop_connection_service_status'); },
      startLocalService() { return window.__TAURI_INTERNALS__.invoke('desktop_start_local_service'); },
      stopLocalService() { return window.__TAURI_INTERNALS__.invoke('desktop_stop_local_service'); }
    }),
    writable: false,
    configurable: false
  });
}
