//! Compiled only into the CI binary. The production bridge gets no test commands.
use crate::{ConfigSource, dashboard_document};
use std::{env, fs, io, path::PathBuf};
use tauri::WebviewWindow;

pub(super) fn fixture_source() -> io::Result<(ConfigSource, PathBuf)> {
    let root = env::var_os("REL_AI_DESKTOP_SMOKE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("an isolated absolute smoke fixture is required"))?;
    let fresh = root.join("relai-config-health-fixture");
    // No existing directory is accepted, and ConfigLocation ignores environment overrides.
    fs::create_dir(&fresh)?;
    let home = fresh.canonicalize()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&home, fs::Permissions::from_mode(0o700))?;
    }
    {
        let state = home.join(".rel-ai-mcp");
        let project = home.join("project");
        fs::create_dir(&state)?;
        fs::create_dir(&project)?;
        let config = serde_json::json!({
            "version": 7,
            "workspaces": {"smoke": {"path": project}},
            "projectAccess": {"directFilesystem": true},
            "computerControl": {"enabled": false},
            "telemetry": {"diagnosticsEnabled": false}
        });
        fs::write(state.join("config.json"), serde_json::to_vec(&config)?)?;
    }
    Ok((ConfigSource::fixture(&home), home))
}

pub(super) fn on_title(window: WebviewWindow, title: String) {
    let (receipt, git) = if cfg!(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    )) {
        ("relai-native-smoke:healthy:1:git=passed", "passed")
    } else {
        (
            "relai-native-smoke:healthy:1:git=unsupported",
            "unsupported",
        )
    };
    if title == receipt && window.url().is_ok_and(|url| dashboard_document(&url)) {
        println!("RELAI_NATIVE_SYSTEM_GIT_RENDERED state={git}");
        #[cfg(all(feature = "desktop-lifecycle-smoke", any(windows, target_os = "linux")))]
        crate::single_instance_smoke::wait_for_second_launch(window);
        #[cfg(not(all(feature = "desktop-lifecycle-smoke", any(windows, target_os = "linux"))))]
        {
            println!("RELAI_NATIVE_DESKTOP_SMOKE_READY state=healthy workspaceCount=1");
            if window.close().is_err() {
                eprintln!("failed to close native dashboard");
            }
        }
    }
}
