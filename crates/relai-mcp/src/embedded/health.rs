//! Typed projection of the canonical read-only configuration Doctor. Do not expose
//! raw reports (which could grow fields), paths or error text over IPC.
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum HealthState {
    #[cfg(any(unix, windows))]
    Healthy,
    #[cfg(any(unix, windows))]
    Attention,
    #[cfg(any(unix, windows))]
    Unavailable,
    #[cfg(not(any(unix, windows)))]
    Unsupported,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigHealth {
    state: HealthState,
    workspace_count: Option<u64>,
}

impl ConfigHealth {
    #[cfg(any(unix, windows))]
    pub(super) fn unavailable() -> Self {
        Self {
            state: HealthState::Unavailable,
            workspace_count: None,
        }
    }

    #[cfg(not(any(unix, windows)))]
    pub fn unsupported() -> Self {
        Self {
            state: HealthState::Unsupported,
            workspace_count: None,
        }
    }

    #[cfg(any(unix, windows))]
    pub(super) fn read(location: &relai_config_domain::ConfigLocation) -> Self {
        let Some((ok, count, findings)) = location.doctor().ok().and_then(|report| {
            Some((
                report["ok"].as_bool()?,
                report["counts"]["workspaces"].as_u64()?,
                report["counts"]["findings"].as_u64()?,
            ))
        }) else {
            return Self::unavailable();
        };
        Self {
            state: if ok && findings == 0 {
                HealthState::Healthy
            } else {
                HealthState::Attention
            },
            workspace_count: Some(count),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    #[cfg(any(unix, windows))]
    #[test]
    fn observes_canonical_config_without_creating_or_leaking_it() {
        use std::fs;
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let location =
            relai_config_domain::ConfigLocation::from_parts(root.clone(), root.clone(), None, None)
                .unwrap();
        let src = crate::embedded::EmbeddedBackend::start(Some(location));
        let dir = root.join(".rel-ai-mcp");
        assert_eq!(
            serde_json::to_value(src.config_health()).unwrap(),
            json!({"state":"attention","workspaceCount":0})
        );
        assert!(!dir.exists());
        fs::create_dir(&dir).unwrap();
        let path = dir.join("config.json");
        let bytes = json!({"version":7,"workspaces":{"private-alias":{"path":root}}}).to_string();
        fs::write(&path, &bytes).unwrap();
        assert_eq!(
            serde_json::to_value(src.config_health()).unwrap(),
            json!({"state":"healthy","workspaceCount":1})
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), bytes);
        fs::write(&path, "{").unwrap();
        assert_eq!(
            serde_json::to_value(src.config_health()).unwrap(),
            json!({"state":"unavailable","workspaceCount":null})
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "{");
        src.close();
        fs::write(&path, &bytes).unwrap();
        assert_eq!(
            serde_json::to_value(src.config_health()).unwrap(),
            json!({"state":"unavailable","workspaceCount":null})
        );
        let unavailable = crate::embedded::EmbeddedBackend::start(None);
        assert_eq!(
            serde_json::to_value(unavailable.config_health()).unwrap(),
            json!({"state":"unavailable","workspaceCount":null})
        );
    }
    #[cfg(not(any(unix, windows)))]
    #[test]
    fn reports_unsupported_instead_of_inventing_health() {
        assert_eq!(
            serde_json::to_value(super::ConfigHealth::unsupported()).unwrap(),
            json!({"state":"unsupported","workspaceCount":null})
        );
    }
}
