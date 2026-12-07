//! Typed projection of the canonical read-only configuration Doctor. Do not expose
//! raw reports (which could grow fields), aliases, paths or error text over IPC.
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum HealthState {
    #[cfg(unix)]
    Healthy,
    #[cfg(unix)]
    Attention,
    #[cfg(unix)]
    Unavailable,
    #[cfg(not(unix))]
    Unsupported,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConfigHealth {
    state: HealthState,
    workspace_count: Option<u64>,
}

pub(crate) struct ConfigSource {
    #[cfg(unix)]
    location: Option<relai_config_domain::ConfigLocation>,
}

impl ConfigSource {
    #[cfg(not(feature = "desktop-smoke"))]
    pub(crate) fn current() -> Self {
        Self {
            #[cfg(unix)]
            location: relai_config_domain::ConfigLocation::from_process().ok(),
        }
    }

    #[cfg(any(test, feature = "desktop-smoke"))]
    pub(crate) fn fixture(home: &std::path::Path) -> Self {
        #[cfg(not(unix))]
        let _ = home;
        Self {
            #[cfg(unix)]
            location: relai_config_domain::ConfigLocation::from_parts(
                home.into(),
                home.into(),
                None,
                None,
            )
            .ok(),
        }
    }

    pub(crate) fn read(&self) -> ConfigHealth {
        #[cfg(unix)]
        {
            if let Some((ok, n, findings)) = self
                .location
                .as_ref()
                .and_then(|loc| loc.doctor().ok())
                .and_then(|doc| {
                    Some((
                        doc["ok"].as_bool()?,
                        doc["counts"]["workspaces"].as_u64()?,
                        doc["counts"]["findings"].as_u64()?,
                    ))
                })
            {
                return ConfigHealth {
                    state: if ok && findings == 0 {
                        HealthState::Healthy
                    } else {
                        HealthState::Attention
                    },
                    workspace_count: Some(n),
                };
            }
            ConfigHealth {
                state: HealthState::Unavailable,
                workspace_count: None,
            }
        }
        #[cfg(not(unix))]
        {
            ConfigHealth {
                state: HealthState::Unsupported,
                workspace_count: None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[cfg(unix)]
    #[test]
    fn observes_canonical_config_without_creating_or_leaking_it() {
        use std::fs;
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let src = ConfigSource::fixture(&root);
        let dir = root.join(".rel-ai-mcp");
        assert_eq!(
            serde_json::to_value(src.read()).unwrap(),
            json!({"state":"attention","workspaceCount":0})
        );
        assert!(!dir.exists());
        fs::create_dir(&dir).unwrap();
        let path = dir.join("config.json");
        let bytes = json!({"version":7,"workspaces":{"private-alias":{"path":root}}}).to_string();
        fs::write(&path, &bytes).unwrap();
        assert_eq!(
            serde_json::to_value(src.read()).unwrap(),
            json!({"state":"healthy","workspaceCount":1})
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), bytes);
        fs::write(&path, "{").unwrap();
        assert_eq!(
            serde_json::to_value(src.read()).unwrap(),
            json!({"state":"unavailable","workspaceCount":null})
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "{");
    }
    #[cfg(not(unix))]
    #[test]
    fn reports_unsupported_instead_of_inventing_health() {
        assert_eq!(
            serde_json::to_value(ConfigSource::fixture(std::path::Path::new(".")).read()).unwrap(),
            json!({"state":"unsupported","workspaceCount":null})
        );
    }
}
