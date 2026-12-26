(appImageUpdates, windowsNsisUpdates) => {
  if (window !== window.top) return;
  const { protocol, hostname, port, username, password, pathname } = location;
  if (!((protocol === 'tauri:' && hostname === 'localhost') ||
        (protocol === 'http:' && hostname === 'tauri.localhost')) ||
      port || username || password || !['/', '/index.html'].includes(pathname)) return;
  Object.defineProperty(window, 'relaiNative', {
    value: Object.freeze({
      readProjectsSummary() { return window.__TAURI_INTERNALS__.invoke('desktop_projects_summary'); },
      openProjectFolder(alias) { return window.__TAURI_INTERNALS__.invoke('desktop_open_project_folder', { alias }); },
      readPrivacyStatus() { return window.__TAURI_INTERNALS__.invoke('desktop_privacy_status'); },
      ...(appImageUpdates ? {
        checkAppImageUpdates() { return window.__TAURI_INTERNALS__.invoke('desktop_check_appimage_updates'); }
      } : {}),
      ...(windowsNsisUpdates ? {
        checkWindowsNsisUpdates() { return window.__TAURI_INTERNALS__.invoke('desktop_check_windows_nsis_updates'); }
      } : {}),
      readGitStatus() { return window.__TAURI_INTERNALS__.invoke('desktop_git_status'); },
      readConnectionServiceStatus() { return window.__TAURI_INTERNALS__.invoke('desktop_connection_service_status'); },
      startLocalService() { return window.__TAURI_INTERNALS__.invoke('desktop_start_local_service'); },
      stopLocalService() { return window.__TAURI_INTERNALS__.invoke('desktop_stop_local_service'); }
    }),
    writable: false,
    configurable: false
  });
}
