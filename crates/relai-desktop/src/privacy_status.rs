//! Redacted IPC response for saved privacy policies. Nothing here applies a
//! setting, starts an exporter, probes another process, or returns paths.
use serde::Serialize;

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum PrivacyStatus {
    #[cfg(any(unix, windows))]
    Ready {
        direct_filesystem: Option<bool>,
        computer_control: Option<bool>,
        diagnostic_telemetry: Option<bool>,
    },
    #[cfg(any(unix, windows))]
    Missing,
    #[cfg(any(unix, windows))]
    Unavailable,
    #[cfg(not(any(unix, windows)))]
    Unsupported,
}

#[cfg(any(unix, windows))]
impl PrivacyStatus {
    pub(crate) fn read(location: Option<&relai_config_domain::ConfigLocation>) -> Self {
        match location.map(|loc| loc.configured_privacy_preferences()) {
            Some(Ok(Some(status))) => Self::Ready {
                direct_filesystem: status.direct_filesystem,
                computer_control: status.computer_control,
                diagnostic_telemetry: status.diagnostic_telemetry,
            },
            Some(Ok(None)) => Self::Missing,
            None | Some(Err(_)) => Self::Unavailable,
        }
    }
}

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::PrivacyStatus;
    use crate::config_health::ConfigSource;
    use serde_json::{json, to_value};
    use std::fs;

    #[test]
    fn exposes_saved_booleans_only_and_does_not_invent_off_on_errors() {
        let temporary = tempfile::tempdir().unwrap();
        let home = temporary.path().canonicalize().unwrap();
        let source = ConfigSource::fixture(&home);
        let read = || to_value(source.privacy_status()).unwrap();
        assert_eq!(read(), json!({"state":"missing"}));
        let dir = home.join(".rel-ai-mcp");
        assert!(!dir.exists());
        fs::create_dir(&dir).unwrap();
        let file = dir.join("config.json");
        let saved = json!({
            "stateDir": home.join("private-state"),
            "projectAccess": {"directFilesystem": true},
            "computerControl": {"enabled": false},
            "telemetry": {"diagnosticsEnabled": false, "endpoint": "https://example.invalid/not-disclosed"}
        }).to_string();
        fs::write(&file, &saved).unwrap();
        assert_eq!(
            read(),
            json!({
                "state":"ready","directFilesystem":true,"computerControl":false,"diagnosticTelemetry":false
            })
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), saved);
        assert!(!home.join("private-state").exists());
        fs::write(&file, b"{}").unwrap();
        assert_eq!(
            read(),
            json!({
                "state":"ready","directFilesystem":null,"computerControl":null,"diagnosticTelemetry":null
            })
        );
        fs::write(&file, b"{").unwrap();
        fs::write(dir.join("config.json.bak"), &saved).unwrap();
        assert_eq!(read(), json!({"state":"unavailable"}));
        assert_eq!(
            to_value(PrivacyStatus::read(None)).unwrap(),
            json!({"state":"unavailable"})
        );
        assert_eq!(fs::read(&file).unwrap(), b"{");
    }
}
