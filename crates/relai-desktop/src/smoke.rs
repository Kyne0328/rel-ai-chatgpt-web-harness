//! Compiled only into the CI binary. The production bridge gets no test commands.
use crate::dashboard_document;
use std::{env, fs, io, path::PathBuf};
use tauri::{Manager, WebviewWindow};

pub(super) fn fixture_home() -> io::Result<PathBuf> {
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
        // Independently authored stock v2 bytes. This sibling exists only in
        // the freshly created smoke root and the placement is deliberately off-screen.
        let stock = home.join("Rel.AI MCP");
        fs::create_dir(&stock)?;
        fs::write(
            stock.join("dashboard-window-state.json"),
            br#"{"version":2,"x":1000000,"y":1000000,"width":934,"height":623}"#,
        )?;
        #[cfg(feature = "desktop-lifecycle-smoke")]
        if let Ok(record) = env::var("REL_AI_DESKTOP_SMOKE_COMPACT_V2") {
            // The CI driver provides only the actual previous run's bounded v2
            // bytes. Never read another profile or permit a caller-selected path.
            if record.len() > 4096 {
                return Err(io::Error::other("invalid compact fixture record"));
            }
            let data: serde_json::Value = serde_json::from_str(&record)?;
            if data["version"].as_u64() != Some(2)
                || !data["x"].as_f64().is_some_and(f64::is_finite)
                || !data["y"].as_f64().is_some_and(f64::is_finite)
                || !data["width"]
                    .as_f64()
                    .is_some_and(|w| (w - 650.).abs() <= 2.)
                || !data["height"]
                    .as_f64()
                    .is_some_and(|h| (h - 450.).abs() <= 2.)
            {
                return Err(io::Error::other("invalid compact fixture geometry"));
            }
            let native = home.join("desktop-profile");
            fs::create_dir(&native)?;
            fs::write(native.join("dashboard-window-state.json"), record)?;
        }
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
    #[cfg(windows)]
    crate::credential_fixture::run(&home)?;
    Ok(home)
}

pub(super) fn on_title(window: WebviewWindow, title: String) {
    // Match GitStatus::read: supported hosts must render a verified version.
    let (receipt, git) = if cfg!(any(
        target_os = "macos",
        all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        )
    )) {
        ("relai-native-smoke:healthy:1:git=passed", "passed")
    } else {
        (
            "relai-native-smoke:healthy:1:git=unsupported",
            "unsupported",
        )
    };
    if title == receipt && window.url().is_ok_and(|url| dashboard_document(&url)) {
        let (saved, requested) = window.state::<crate::window_placement::Session>().evidence;
        let measured = window
            .inner_size()
            .ok()
            .zip(window.scale_factor().ok())
            .filter(|(_, scale)| scale.is_finite() && *scale > 0.)
            .map(|(size, scale)| size.to_logical::<f64>(scale));
        #[cfg(feature = "desktop-lifecycle-smoke")]
        let reopening = env::var_os("REL_AI_DESKTOP_SMOKE_COMPACT_V2").is_some();
        #[cfg(not(feature = "desktop-lifecycle-smoke"))]
        let reopening = false;
        if reopening {
            // The unchanged stock sibling still contains the 934×623 off-screen
            // record. Falling back to it or to the stock restore floor must fail.
            let compact = |w: f64, h: f64| (w - 650.).abs() <= 2. && (h - 450.).abs() <= 2.;
            if !saved.is_some_and(|r| compact(r.width, r.height))
                || !compact(requested.width, requested.height)
                || !measured.is_some_and(|r| compact(r.width, r.height))
            {
                eprintln!(
                    "Native compact reopen mismatch: saved {saved:?}, requested {requested:?}, measured {measured:?}"
                );
                window.app_handle().exit(1);
                return;
            }
            println!("RELAI_NATIVE_COMPACT_SESSION_REOPENED");
        } else if !saved.is_some_and(|r| {
            r.x == 1000000. && r.y == 1000000. && r.width == 934. && r.height == 623.
        }) || requested.x >= 1000000.
            || requested.y >= 1000000.
            || requested.width > 934.
            || requested.height > 623.
            || !measured.is_some_and(|m| {
                (m.width - requested.width).abs() <= 2. && (m.height - requested.height).abs() <= 2.
            })
        {
            eprintln!(
                "Native restore size mismatch: requested {requested:?}, measured {measured:?}"
            );
            window.app_handle().exit(1);
            return;
        }
        println!("RELAI_NATIVE_WINDOW_SESSION_RESTORED measured={measured:?}");
        println!("RELAI_NATIVE_SYSTEM_GIT_RENDERED state={git}");
        #[cfg(all(
            windows,
            feature = "windows-primary-credential",
            not(feature = "desktop-lifecycle-smoke")
        ))]
        crate::primary_settings::smoke::select_and_finish(window);
        #[cfg(all(feature = "desktop-lifecycle-smoke", any(windows, target_os = "linux")))]
        crate::single_instance_smoke::wait_for_second_launch(window);
        #[cfg(not(any(
            all(feature = "desktop-lifecycle-smoke", any(windows, target_os = "linux")),
            all(windows, feature = "windows-primary-credential")
        )))]
        {
            println!("RELAI_NATIVE_DESKTOP_SMOKE_READY state=healthy workspaceCount=1");
            if window.close().is_err() {
                eprintln!("failed to close native dashboard");
            }
        }
    }
}
