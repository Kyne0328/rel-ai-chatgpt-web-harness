//! The main-process lifecycle queue owns ordering, the visible session, and
//! login-item integration. Its packaged Windows records live in exactly one
//! userData slot and its backup. No paths, programs, or login actions on stdin.
use super::{invalid, publish, publish_bytes, read_bytes};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{io, path::Path};

const MAX_INPUT: usize = 8192;
const VERSION: &str = env!("RELAI_MANIFEST_APPLICATION_VERSION");
const RELEASE_BASE64: &str = env!("RELAI_MANIFEST_BYTES_BASE64");

fn compiled_manifest() -> io::Result<Vec<u8>> {
    STANDARD.decode(RELEASE_BASE64).map_err(|_| invalid())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Release {
    application_version: String,
    protocol_version: String,
    tool_surface_version: u32,
    tool_count: u32,
    manifest_hash: String,
    schema_version: u32,
}

// Derive the same refresh key as the original dashboard, but only from
// the exact six bound release fields. No profile or client supplies a key.
fn revision(bytes: &[u8]) -> io::Result<String> {
    if bytes != compiled_manifest()?.as_slice() {
        return Err(invalid());
    }
    let m: Release = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if m.application_version != VERSION
        || m.protocol_version.is_empty()
        || m.protocol_version.len() > 40
        || m.manifest_hash.is_empty()
        || m.manifest_hash.len() > 80
        || m.tool_surface_version == 0
        || m.tool_count == 0
        || m.schema_version == 0
        || !m
            .protocol_version
            .bytes()
            .chain(m.manifest_hash.bytes())
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(invalid());
    }
    Ok(format!(
        "{}:{}:{}:{}:{}",
        m.protocol_version, m.tool_surface_version, m.tool_count, m.manifest_hash, m.schema_version
    ))
}

#[cfg(windows)]
fn installed_manifest() -> io::Result<Vec<u8>> {
    let exe = std::env::current_exe()?;
    let root = super::build_status::resources_root(&exe).ok_or_else(invalid)?;
    let _package = super::pin_profile(exe.parent().ok_or_else(invalid)?)?;
    read_bytes(&root.join("release-manifest.json"))?.ok_or_else(invalid)
}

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

// Preserve the previous JS decisions for partial, legacy and malformed
// records. Objects and arrays are filtered from this read before use.
fn present(value: &Value) -> bool {
    match value {
        Value::String(text) => !text.is_empty(),
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        Value::Bool(flag) => *flag,
        _ => false,
    }
}

fn matches_revision(value: &Value, key: &str) -> Option<bool> {
    let Some(text) = value.as_str() else {
        return present(value).then_some(false);
    };
    // The verified key is short, ASCII and has no whitespace. Collapsing
    // embedded whitespace or clipping long text can never produce a match.
    // ECMAScript whitespace includes BOM but not NEXT LINE.
    let text = text.trim_matches(|c: char| c == '\u{feff}' || (c != '\u{85}' && c.is_whitespace()));
    (!text.is_empty()).then_some(text == key)
}

fn startup_state(value: Value, key: &str) -> Value {
    let mut fields = match value {
        Value::Object(fields) => fields,
        _ => Default::default(),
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
    // A version-changing relaunch is not a crash, even if the old process
    // left a running flag. Missing durable notice tracking means "migrate",
    // whereas a present empty value means the user already acknowledged it.
    let first_launch = !fields.get("version").is_some_and(present);
    let updated = !first_launch && fields.get("version").and_then(Value::as_str) != Some(VERSION);
    let running = fields.remove("running") == Some(Value::Bool(true));
    let changed = fields
        .remove("connectorRevision")
        .as_ref()
        .and_then(|old| matches_revision(old, key))
        .map_or(updated, |same| !same);
    let pending = fields.get("pendingConnectorRefreshRevision");
    let notify = (!first_launch && (changed || pending.is_none()))
        || pending.and_then(|old| matches_revision(old, key)) == Some(true);
    fields.insert("firstLaunch".into(), json!(first_launch));
    fields.insert("updated".into(), json!(updated));
    fields.insert(
        "recoveredAfterUncleanShutdown".into(),
        json!(running && !updated),
    );
    fields.insert(
        "pendingConnectorRefreshRevision".into(),
        json!(if notify { key } else { "" }),
    );
    Value::Object(fields)
}

fn dispatch(profile: &Path, bytes: &[u8], manifest: &[u8]) -> io::Result<Value> {
    if bytes.len() > MAX_INPUT {
        return Err(invalid());
    }
    let request: Request = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    // Establish package identity before reading, restoring or replacing state.
    let key = revision(manifest)?;
    #[cfg(windows)]
    let _held = super::pin_profile(profile)?;
    let path = profile.join("desktop-lifecycle.json");
    let backup = profile.join("desktop-lifecycle.json.bak");
    let current = read_bytes(&path)?;
    match request {
        Request::Save { state } => {
            if !state.valid()
                || state.version != VERSION
                || state.connector_revision != key
                || (!state.pending_connector_refresh_revision.is_empty()
                    && state.pending_connector_refresh_revision != key)
            {
                return Err(invalid());
            }
            if let Some(previous) = current {
                publish_bytes(&backup, &previous, || {})?;
            }
            publish(&path, &state, || {})?;
            Ok(json!({"saved":true}))
        }
        Request::Read {} => {
            let receipt = |state: Value| {
                json!({
                    "state":startup_state(state, &key),"version":VERSION,"connectorRevision":key
                })
            };
            let Some(current) = current else {
                return Ok(receipt(json!({})));
            };
            if let Ok(value) = serde_json::from_slice(&current) {
                return Ok(receipt(value));
            }
            let Some(saved) = read_bytes(&backup)? else {
                return Ok(receipt(json!({})));
            };
            let Ok(value) = serde_json::from_slice(&saved) else {
                return Ok(receipt(json!({})));
            };
            if let Ok(state) = serde_json::from_slice::<State>(&saved) {
                publish(&path, &state, || {})?;
            } else {
                publish(&path, &value, || {})?;
            }
            Ok(receipt(value))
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
    let result = dispatch(&std::env::current_dir()?, &input, &installed_manifest()?)?;
    serde_json::to_writer(io::stdout().lock(), &result)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    const READ: &[u8] = br#"{"op":"read"}"#;

    fn handle(profile: &Path, bytes: &[u8]) -> io::Result<Value> {
        dispatch(profile, bytes, &compiled_manifest().unwrap())
    }

    #[test]
    fn revision_uses_only_the_matching_release() {
        let release = compiled_manifest().unwrap();
        assert_eq!(base64::Engine::encode(&STANDARD, &release), RELEASE_BASE64);
        let manifest: Value = serde_json::from_slice(&release).unwrap();
        let actual = revision(&release).unwrap();
        assert_eq!(
            actual,
            format!(
                "{}:{}:{}:{}:{}",
                manifest["protocolVersion"].as_str().unwrap(),
                manifest["toolSurfaceVersion"],
                manifest["toolCount"],
                manifest["manifestHash"].as_str().unwrap(),
                manifest["schemaVersion"]
            )
        );
        assert!(revision(b"").is_err());
        let mut wrong = release.clone();
        wrong[0] ^= 1;
        assert!(revision(&wrong).is_err());
        let mut padded = release;
        padded.push(b' ');
        assert_eq!(serde_json::from_slice::<Value>(&padded).unwrap(), manifest);
        assert!(revision(&padded).is_err());
        for (name, wrong) in [
            ("applicationVersion", json!("0.0.1")),
            ("protocolVersion", json!("old")),
            ("toolSurfaceVersion", json!(0)),
            ("toolCount", json!(0)),
            ("manifestHash", json!("other")),
            ("schemaVersion", json!(0)),
        ] {
            let mut changed = manifest.clone();
            changed[name] = wrong;
            assert!(revision(&serde_json::to_vec(&changed).unwrap()).is_err());
        }
    }

    fn request() -> Value {
        let key = revision(&compiled_manifest().unwrap()).unwrap();
        json!({"op":"save","state":{
            "version":VERSION,"connectorRevision":key,"pendingConnectorRefreshRevision":key,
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
        let key = revision(&compiled_manifest().unwrap()).unwrap();
        assert_eq!(
            handle(path, READ).unwrap(),
            json!({"state":{"firstLaunch":true,"updated":false,
                "recoveredAfterUncleanShutdown":false,"pendingConnectorRefreshRevision":""},
                "version":VERSION,"connectorRevision":key})
        );
        assert!(!file.exists());
        fs::write(&file, b"{").unwrap();
        assert!(dispatch(path, READ, b"{}").is_err());
        assert_eq!(fs::read(&file).unwrap(), b"{");
        assert_eq!(
            handle(path, READ).unwrap(),
            json!({"state":{"version":"1.1.0","keepAwake":true,"firstLaunch":false,
                "updated":true,"recoveredAfterUncleanShutdown":false,"pendingConnectorRefreshRevision":key},
                "version":VERSION,"connectorRevision":key})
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
        assert!(restored.get("running").is_none());
        assert!(restored.get("connectorRevision").is_none());
        assert_eq!(restored["recoveredAfterUncleanShutdown"], false);
        assert_eq!(restored["launchCount"], 2);
        assert_eq!(restored["pendingConnectorRefreshRevision"], key);
        assert!(restored.get("launchId").is_none());
        assert_eq!(fs::read_dir(path).unwrap().count(), 2);
    }

    #[test]
    fn read_decides_recovery_upgrade_and_refresh_without_consuming_the_notice() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("desktop-lifecycle.json");
        let key = revision(&compiled_manifest().unwrap()).unwrap();
        let older = format!("{VERSION}-previous");
        let observe = |prior: Value| {
            let bytes = serde_json::to_vec(&prior).unwrap();
            fs::write(&file, &bytes).unwrap();
            let result = handle(root.path(), READ).unwrap();
            assert_eq!(fs::read(&file).unwrap(), bytes);
            let state = &result["state"];
            assert!(state.get("running").is_none() && state.get("connectorRevision").is_none());
            json!([
                state["firstLaunch"],
                state["updated"],
                state["recoveredAfterUncleanShutdown"],
                state["pendingConnectorRefreshRevision"]
            ])
        };
        let mut previous = request()["state"].clone();
        assert_eq!(observe(previous.clone()), json!([false, false, true, key]));
        previous["pendingConnectorRefreshRevision"] = json!("");
        assert_eq!(observe(previous.clone()), json!([false, false, true, ""]));
        previous["version"] = json!(older);
        assert_eq!(observe(previous.clone()), json!([false, true, false, ""]));
        previous
            .as_object_mut()
            .unwrap()
            .remove("connectorRevision");
        assert_eq!(observe(previous.clone()), json!([false, true, false, key]));
        previous["version"] = json!(VERSION);
        previous["running"] = json!(false);
        previous["connectorRevision"] = json!("changed");
        assert_eq!(observe(previous.clone()), json!([false, false, false, key]));
        previous["connectorRevision"] = json!(format!("\u{feff} {key}\n"));
        previous["pendingConnectorRefreshRevision"] = json!("obsolete");
        assert_eq!(observe(previous.clone()), json!([false, false, false, ""]));
        previous
            .as_object_mut()
            .unwrap()
            .remove("pendingConnectorRefreshRevision");
        assert_eq!(observe(previous), json!([false, false, false, key]));
        // Computed decisions in an old file are not a trusted receipt.
        assert_eq!(
            observe(json!({"updated":true,"firstLaunch":false,
            "recoveredAfterUncleanShutdown":true})),
            json!([true, false, false, ""])
        );
        assert!(!root.path().join("desktop-lifecycle.json.bak").exists());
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
            ("version", json!("other")),
            ("connectorRevision", json!("old")),
            ("pendingConnectorRefreshRevision", json!("other")),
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
