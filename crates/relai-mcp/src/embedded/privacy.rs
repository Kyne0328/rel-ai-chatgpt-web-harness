//! Redacted IPC response for saved privacy policies. Nothing here applies a
//! setting, starts an exporter, probes another process, or returns paths.
use serde::Serialize;

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum PrivacyStatus {
    #[cfg(any(unix, windows))]
    Ready {
        #[serde(skip)]
        // Settings consumes explicit choices, not this Electron Projects projection.
        project_file_access: ProjectFileAccess,
        direct_filesystem: Option<bool>,
        computer_control: Option<bool>,
        diagnostic_telemetry: Option<bool>,
    },
    #[cfg(any(unix, windows))]
    Missing,
    Unavailable,
    #[cfg(not(any(unix, windows)))]
    Unsupported,
}

#[cfg(any(unix, windows))]
impl PrivacyStatus {
    pub(crate) fn read(location: Option<&relai_config_domain::ConfigLocation>) -> Self {
        match location.map(|loc| loc.configured_privacy_preferences()) {
            Some(Ok(Some(status))) => Self::Ready {
                project_file_access: ProjectFileAccess::from(status.project_file_access),
                direct_filesystem: status.direct_filesystem,
                computer_control: status.computer_control,
                diagnostic_telemetry: status.diagnostic_telemetry,
            },
            Some(Ok(None)) => Self::Missing,
            None | Some(Err(_)) => Self::Unavailable,
        }
    }
}

impl PrivacyStatus {
    /// The Electron Projects card receives just the saved, normalized file
    /// access choice. Never expose the other private preferences on that route.
    pub fn project_file_access(&self) -> ProjectFileAccess {
        match self {
            #[cfg(any(unix, windows))]
            Self::Ready {
                project_file_access,
                ..
            } => *project_file_access,
            #[cfg(any(unix, windows))]
            Self::Missing => ProjectFileAccess::Missing,
            Self::Unavailable => ProjectFileAccess::Unavailable,
            #[cfg(not(any(unix, windows)))]
            Self::Unsupported => ProjectFileAccess::Unsupported,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum ProjectFileAccess {
    On,
    Off,
    Missing,
    Unavailable,
    Unsupported,
}

impl From<bool> for ProjectFileAccess {
    fn from(enabled: bool) -> Self {
        if enabled { Self::On } else { Self::Off }
    }
}

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::PrivacyStatus;
    use crate::embedded::EmbeddedBackend;
    use relai_config_domain::ConfigLocation;
    use serde_json::{json, to_value};
    use std::fs;

    #[test]
    fn exposes_saved_booleans_only_and_does_not_invent_off_on_errors() {
        let temporary = tempfile::tempdir().unwrap();
        let home = temporary.path().canonicalize().unwrap();
        let source = EmbeddedBackend::start(Some(
            ConfigLocation::from_parts(home.clone(), home.clone(), None, None).unwrap(),
        ));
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
        fs::write(&file, br#"{"projectAccess":{"directFilesystem":"TRUE"}}"#).unwrap();
        assert_eq!(
            to_value(source.privacy_status().project_file_access()).unwrap(),
            json!({"state":"on"})
        );
        assert!(
            read()["directFilesystem"].is_null(),
            "Settings must not fabricate an explicit boolean"
        );
        fs::write(&file, b"{").unwrap();
        fs::write(dir.join("config.json.bak"), &saved).unwrap();
        assert_eq!(read(), json!({"state":"unavailable"}));
        assert_eq!(
            to_value(PrivacyStatus::read(None)).unwrap(),
            json!({"state":"unavailable"})
        );
        assert_eq!(fs::read(&file).unwrap(), b"{");
        source.close();
        fs::write(&file, &saved).unwrap();
        assert_eq!(read(), json!({"state":"unavailable"}));
    }
}
