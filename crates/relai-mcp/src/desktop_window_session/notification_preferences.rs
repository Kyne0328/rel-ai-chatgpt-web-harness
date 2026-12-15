//! Private Windows window-session store. The existing Electron preference
//! policy supplies a complete normalized snapshot for each save. Never accept
//! a path, notification body, or delivery request from this protocol.
use super::{invalid, publish, publish_bytes, read_bytes};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{io, path::Path};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
enum Request {
    Read {},
    Save { preferences: Preferences },
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Preferences {
    enabled: bool,
    task_completed: bool,
    errors: bool,
    connection_status: bool,
    application_updates: bool,
    ignored_update_version: String,
}

// Stock partial and older documents use the same JS normalization/defaults.
// No unknown field or user-selected extra value is echoed to the dashboard.
fn selected(value: &Value) -> Value {
    let mut fields = serde_json::Map::new();
    for name in [
        "enabled",
        "taskCompleted",
        "errors",
        "connectionStatus",
        "applicationUpdates",
    ] {
        if let Some(flag) = value[name].as_bool() {
            fields.insert(name.to_owned(), Value::Bool(flag));
        }
    }
    if let Some(version) = value["ignoredUpdateVersion"].as_str() {
        fields.insert("ignoredUpdateVersion".into(), Value::String(version.into()));
    }
    Value::Object(fields)
}

fn handle(profile: &Path, input: &[u8]) -> io::Result<Value> {
    if input.len() > 2048 {
        return Err(invalid());
    }
    let request = serde_json::from_slice::<Request>(input).map_err(|_| invalid())?;
    #[cfg(windows)]
    let _profile = super::pin_profile(profile)?;
    let file = profile.join("desktop-notifications.json");
    let backup = profile.join("desktop-notifications.json.bak");
    let current = read_bytes(&file)?;
    match request {
        Request::Save { preferences } => {
            // A truncated 80-unit version is 79 units followed by "...".
            if preferences.ignored_update_version.encode_utf16().count() > 82 {
                return Err(invalid());
            }
            if let Some(bytes) = current {
                publish_bytes(&backup, &bytes, || {})?;
            }
            publish(&file, &preferences, || {})?;
            Ok(json!({"saved":true}))
        }
        Request::Read {} => {
            let empty = || json!({"preferences":{}, "recovered":false});
            let Some(bytes) = current else {
                return Ok(empty());
            };
            if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
                return Ok(json!({"preferences":selected(&value), "recovered":false}));
            }
            let Some(saved) = read_bytes(&backup)? else {
                return Ok(empty());
            };
            let Ok(value) = serde_json::from_slice::<Value>(&saved) else {
                return Ok(empty());
            };
            // Never rotate a corrupt primary over the last good document.
            if let Ok(doc) = serde_json::from_slice::<Preferences>(&saved) {
                publish(&file, &doc, || {})?;
            } else {
                publish(&file, &value, || {})?;
            }
            Ok(json!({"preferences":selected(&value), "recovered":true}))
        }
    }
}

#[cfg(windows)]
pub(crate) fn serve() -> io::Result<()> {
    use std::io::Read;
    let mut input = Vec::new();
    io::stdin().lock().take(2049).read_to_end(&mut input)?;
    let result = handle(&std::env::current_dir()?, &input)?;
    serde_json::to_writer(io::stdout().lock(), &result)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    const READ: &[u8] = br#"{"op":"read"}"#;
    const SAVE: &[u8] = br#"{"op":"save","preferences":{"enabled":false,"taskCompleted":true,"errors":false,"connectionStatus":true,"applicationUpdates":false,"ignoredUpdateVersion":"1.4.1"}}"#;

    #[test]
    fn stock_mute_legacy_backup_and_atomic_recovery() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        let file = path.join("desktop-notifications.json");
        let backup = path.join("desktop-notifications.json.bak");
        let prior = br#"{"enabled":false,"unknown":"not published","errors":"bad"}"#;
        fs::write(&backup, prior).unwrap();
        assert_eq!(handle(path, READ).unwrap()["preferences"], json!({}));
        assert!(!file.exists());
        fs::write(&file, b"{").unwrap();
        assert_eq!(
            handle(path, READ).unwrap(),
            json!({"preferences":{"enabled":false},"recovered":true})
        );
        assert_eq!(fs::read(&backup).unwrap(), prior);
        let old = fs::read(&file).unwrap();
        assert_eq!(handle(path, SAVE).unwrap(), json!({"saved":true}));
        assert_eq!(fs::read(&backup).unwrap(), old);
        let data = handle(path, READ).unwrap();
        assert_eq!(
            data["preferences"],
            serde_json::from_slice::<Value>(SAVE).unwrap()["preferences"]
        );
        assert_eq!(data["recovered"], false);
        assert_eq!(fs::read_dir(path).unwrap().count(), 2);
    }

    #[test]
    fn rejects_paths_links_delivery_and_oversize_without_publication() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        for invalid_request in [
            r#"{"op":"read","path":"../other"}"#,
            r#"{"op":"show","title":"invalid"}"#,
            r#"{"op":"save","preferences":{"enabled":true}}"#,
        ] {
            assert!(handle(path, invalid_request.as_bytes()).is_err());
        }
        let long = std::str::from_utf8(SAVE)
            .unwrap()
            .replace("1.4.1", &"v".repeat(83));
        assert!(handle(path, long.as_bytes()).is_err());
        assert!(handle(path, &vec![b' '; 2049]).is_err());
        assert_eq!(fs::read_dir(path).unwrap().count(), 0);
        handle(path, SAVE).unwrap();
        let file = path.join("desktop-notifications.json");
        let original = fs::read(&file).unwrap();
        let backup = path.join("desktop-notifications.json.bak");
        let other = path.join("other");
        fs::write(&other, b"unchanged").unwrap();
        fs::hard_link(&other, &backup).unwrap();
        assert!(handle(path, SAVE).is_err());
        assert_eq!(fs::read(&file).unwrap(), original);
        assert_eq!(fs::read(&other).unwrap(), b"unchanged");
        fs::remove_file(&backup).unwrap();
        fs::hard_link(&file, &backup).unwrap();
        assert!(handle(path, READ).is_err());
        assert!(handle(path, SAVE).is_err());
        assert_eq!(fs::read(&file).unwrap(), original);
    }
}
