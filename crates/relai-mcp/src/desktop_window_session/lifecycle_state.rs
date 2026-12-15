//! The main-process lifecycle queue owns ordering, the visible session, and
//! login-item integration. Its packaged Windows records live in exactly one
//! userData slot and its backup. No paths, programs, or login actions on stdin.
use super::{invalid, publish, publish_bytes, read_bytes};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{io, path::Path};

const MAX_INPUT: usize = 8192;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
enum Request {
    Read {},
    Save { state: State },
}

// The original desktop-lifecycle.json order is retained when publishing.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct State {
    version: String,
    connector_revision: String,
    pending_connector_refresh_revision: String,
    running: bool,
    launch_id: String,
    launch_count: u64,
    launched_at: String,
    last_clean_exit_at: String,
    keep_awake: bool,
    keep_running_on_close: bool,
    pulse_enabled: bool,
    theme_preference: String,
    auto_download_updates: bool,
    update_channel: String,
    reduced_background_work: bool,
}

impl State {
    fn valid(&self) -> bool {
        self.version.encode_utf16().count() <= 80
            && self.connector_revision.encode_utf16().count() <= 240
            && self
                .pending_connector_refresh_revision
                .encode_utf16()
                .count()
                <= 240
            && self.launch_count <= 9_007_199_254_740_991
            && self.launch_id.len() <= 36
            && (!self.running || !self.launch_id.is_empty())
            && self.launched_at.encode_utf16().count() <= 80
            && self.last_clean_exit_at.encode_utf16().count() <= 80
            && matches!(self.theme_preference.as_str(), "dark" | "light" | "system")
            && matches!(self.update_channel.as_str(), "beta" | "stable")
    }
}

fn prior(value: Value) -> Value {
    // Carry only fields consumed by start(). Don't synthesize a missing
    // pending revision: its absence is how old refresh notices are migrated.
    let Value::Object(mut fields) = value else {
        return json!({});
    };
    fields.retain(|name, value| {
        matches!(
            name.as_str(),
            "version"
                | "connectorRevision"
                | "pendingConnectorRefreshRevision"
                | "running"
                | "launchCount"
                | "lastCleanExitAt"
                | "keepAwake"
                | "keepRunningOnClose"
                | "pulseEnabled"
                | "themePreference"
                | "autoDownloadUpdates"
                | "updateChannel"
                | "reducedBackgroundWork"
        ) && !value.is_object()
            && !value.is_array()
    });
    Value::Object(fields)
}

fn handle(profile: &Path, bytes: &[u8]) -> io::Result<Value> {
    if bytes.len() > MAX_INPUT {
        return Err(invalid());
    }
    let request: Request = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    #[cfg(windows)]
    let _held = super::pin_profile(profile)?;
    let path = profile.join("desktop-lifecycle.json");
    let backup = profile.join("desktop-lifecycle.json.bak");
    let current = read_bytes(&path)?;
    match request {
        Request::Save { state } => {
            if !state.valid() {
                return Err(invalid());
            }
            if let Some(previous) = current {
                publish_bytes(&backup, &previous, || {})?;
            }
            publish(&path, &state, || {})?;
            Ok(json!({"saved":true}))
        }
        Request::Read {} => {
            let empty = || json!({"state":{}});
            let Some(current) = current else {
                return Ok(empty());
            };
            if let Ok(value) = serde_json::from_slice(&current) {
                return Ok(json!({"state":prior(value)}));
            }
            let Some(saved) = read_bytes(&backup)? else {
                return Ok(empty());
            };
            let Ok(value) = serde_json::from_slice(&saved) else {
                return Ok(empty());
            };
            if let Ok(state) = serde_json::from_slice::<State>(&saved) {
                publish(&path, &state, || {})?;
            } else {
                publish(&path, &value, || {})?;
            }
            Ok(json!({"state":prior(value)}))
        }
    }
}

#[cfg(windows)]
pub(crate) fn serve() -> io::Result<()> {
    use std::io::Read;
    let mut input = Vec::new();
    io::stdin()
        .lock()
        .take(MAX_INPUT as u64 + 1)
        .read_to_end(&mut input)?;
    let result = handle(&std::env::current_dir()?, &input)?;
    serde_json::to_writer(io::stdout().lock(), &result)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    const READ: &[u8] = br#"{"op":"read"}"#;

    fn request() -> Value {
        json!({"op":"save","state":{
            "version":"1.3.0","connectorRevision":"r2","pendingConnectorRefreshRevision":"r2",
            "running":true,"launchId":"00000000-0000-4000-8000-000000000001","launchCount":2,
            "launchedAt":"2026-11-29T00:00:00.000Z","lastCleanExitAt":"",
            "keepAwake":false,"keepRunningOnClose":true,"pulseEnabled":true,"themePreference":"system",
            "autoDownloadUpdates":false,"updateChannel":"beta","reducedBackgroundWork":true
        }})
    }

    #[test]
    fn missing_legacy_recovery_and_clean_after_running() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        let file = path.join("desktop-lifecycle.json");
        let backup = path.join("desktop-lifecycle.json.bak");
        let prior = br#"{"version":"1.1.0","keepAwake":true,"extra":"not returned"}"#;
        fs::write(&backup, prior).unwrap();
        assert_eq!(handle(path, READ).unwrap(), json!({"state":{}}));
        assert!(!file.exists());
        fs::write(&file, b"{").unwrap();
        assert_eq!(
            handle(path, READ).unwrap(),
            json!({"state":{"version":"1.1.0","keepAwake":true}})
        );
        assert_eq!(fs::read(&backup).unwrap(), prior);
        let legacy = fs::read(&file).unwrap();
        let mut save = request();
        assert_eq!(
            handle(path, &serde_json::to_vec(&save).unwrap()).unwrap(),
            json!({"saved":true})
        );
        assert_eq!(fs::read(&backup).unwrap(), legacy);
        let running = fs::read(&file).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&running).unwrap(),
            save["state"]
        );
        save["state"]["running"] = json!(false);
        save["state"]["lastCleanExitAt"] = json!("2026-11-30T00:00:00.000Z");
        handle(path, &serde_json::to_vec(&save).unwrap()).unwrap();
        assert_eq!(fs::read(&backup).unwrap(), running);
        let restored = &handle(path, READ).unwrap()["state"];
        assert_eq!(restored["running"], false);
        assert_eq!(restored["launchCount"], 2);
        assert_eq!(restored["pendingConnectorRefreshRevision"], "r2");
        assert!(restored.get("launchId").is_none());
        assert_eq!(fs::read_dir(path).unwrap().count(), 2);
    }

    #[test]
    fn refuses_launch_actions_paths_and_invalid_replacements() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        let file = path.join("desktop-lifecycle.json");
        let backup = path.join("desktop-lifecycle.json.bak");
        handle(path, &serde_json::to_vec(&request()).unwrap()).unwrap();
        let running = fs::read(&file).unwrap();
        for (name, bad) in [
            ("path", json!("../other")),
            ("launchAtLogin", json!(true)),
            ("themePreference", json!("sepia")),
            ("updateChannel", json!("nightly")),
            ("launchCount", json!(-1)),
            ("launchId", json!("")),
            ("connectorRevision", json!("x".repeat(241))),
        ] {
            let mut save = request();
            save["state"][name] = bad;
            assert!(handle(path, &serde_json::to_vec(&save).unwrap()).is_err());
        }
        assert!(handle(path, br#"{"op":"login"}"#).is_err());
        assert!(handle(path, br#"{"op":"read","path":"other"}"#).is_err());
        assert!(handle(path, &vec![b' '; MAX_INPUT + 1]).is_err());
        assert!(!backup.exists());
        let other = path.join("owned");
        fs::write(&other, b"unchanged").unwrap();
        fs::hard_link(&other, &backup).unwrap();
        assert!(handle(path, &serde_json::to_vec(&request()).unwrap()).is_err());
        assert_eq!(fs::read(&file).unwrap(), running);
        assert_eq!(fs::read(&other).unwrap(), b"unchanged");
    }
}
