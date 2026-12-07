//! Typed projection of the canonical read-only configuration Doctor. Do not expose
//! raw reports (which could grow fields), paths or error text over IPC.
use crate::privacy_status::PrivacyStatus;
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
pub(crate) struct ConfigHealth {
    state: HealthState,
    workspace_count: Option<u64>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum ProjectsState {
    #[cfg(any(unix, windows))]
    Ready,
    #[cfg(any(unix, windows))]
    Missing,
    #[cfg(any(unix, windows))]
    Unavailable,
    #[cfg(not(any(unix, windows)))]
    Unsupported,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectList {
    state: ProjectsState,
    names: Vec<String>,
    omitted_count: usize,
}

pub(crate) struct ConfigSource {
    #[cfg(any(unix, windows))]
    location: Option<relai_config_domain::ConfigLocation>,
}

impl ConfigSource {
    #[cfg(not(feature = "desktop-smoke"))]
    pub(crate) fn current() -> Self {
        Self {
            #[cfg(any(unix, windows))]
            location: relai_config_domain::ConfigLocation::from_process().ok(),
        }
    }

    #[cfg(any(test, feature = "desktop-smoke"))]
    pub(crate) fn fixture(home: &std::path::Path) -> Self {
        #[cfg(not(any(unix, windows)))]
        let _ = home;
        Self {
            #[cfg(any(unix, windows))]
            location: relai_config_domain::ConfigLocation::from_parts(
                home.into(),
                home.into(),
                None,
                None,
            )
            .ok(),
        }
    }

    pub(crate) fn privacy_status(&self) -> PrivacyStatus {
        #[cfg(any(unix, windows))]
        return PrivacyStatus::read(self.location.as_ref());
        #[cfg(not(any(unix, windows)))]
        return PrivacyStatus::Unsupported;
    }

    pub(crate) fn list_projects(&self) -> ProjectList {
        #[cfg(any(unix, windows))]
        let state = match self
            .location
            .as_ref()
            .map(|loc| loc.configured_project_names())
        {
            Some(Ok(Some(projects))) => {
                return ProjectList {
                    state: ProjectsState::Ready,
                    names: projects.names,
                    omitted_count: projects.omitted_count,
                };
            }
            Some(Ok(None)) => ProjectsState::Missing,
            Some(Err(_)) | None => ProjectsState::Unavailable,
        };
        #[cfg(not(any(unix, windows)))]
        let state = ProjectsState::Unsupported;
        ProjectList {
            state,
            names: Vec::new(),
            omitted_count: 0,
        }
    }

    pub(crate) fn read(&self) -> ConfigHealth {
        #[cfg(any(unix, windows))]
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
        #[cfg(not(any(unix, windows)))]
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
    #[cfg(any(unix, windows))]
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
    #[cfg(any(unix, windows))]
    #[test]
    fn lists_only_bounded_display_names_from_the_owner_checked_primary() {
        use std::fs;
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let source = ConfigSource::fixture(&root);
        let directory = root.join(".rel-ai-mcp");
        let path = directory.join("config.json");
        let checked = || serde_json::to_value(source.list_projects()).unwrap();
        assert_eq!(
            checked(),
            json!({"state":"missing","names":[],"omittedCount":0})
        );
        assert!(!directory.exists());

        fs::create_dir(&directory).unwrap();
        fs::write(&path, br#"{"version":7,"workspaces":{}}"#).unwrap();
        assert_eq!(
            checked(),
            json!({"state":"ready","names":[],"omittedCount":0})
        );

        let bytes = serde_json::to_vec(&json!({
            "version":7, "workspaces":{
                "Build.Api":{"path":"//not-probed.local/private-project", "repoSlug":"sensitive-owner/repo"},
                "app":{"path":root.join("missing-root"), "sourcePaths":[root.join("private-project")]},
                "absolute/private-name":{"path":root},
                "\n<unsafe>":{"path":root},
            }
        })).unwrap();
        fs::write(&path, &bytes).unwrap();
        assert_eq!(
            checked(),
            json!({"state":"ready","names":["app","Build.Api"],"omittedCount":2})
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert!(!root.join("missing-root").exists());

        let workspaces = (0..65)
            .map(|id| (format!("project-{id:02}"), json!({"path":root})))
            .collect::<serde_json::Map<_, _>>();
        fs::write(
            &path,
            serde_json::to_vec(&json!({"version":7, "workspaces":workspaces})).unwrap(),
        )
        .unwrap();
        let expected = (0..64)
            .map(|id| format!("project-{id:02}"))
            .collect::<Vec<_>>();
        assert_eq!(
            checked(),
            json!({"state":"ready","names":expected,"omittedCount":1})
        );

        fs::write(&path, b"{").unwrap();
        fs::write(directory.join("config.json.bak"), &bytes).unwrap();
        assert_eq!(
            checked(),
            json!({"state":"unavailable","names":[],"omittedCount":0})
        );
        assert_eq!(fs::read(&path).unwrap(), b"{");
        #[cfg(unix)]
        {
            fs::remove_file(&path).unwrap();
            std::os::unix::fs::symlink(directory.join("config.json.bak"), &path).unwrap();
            assert_eq!(
                checked(),
                json!({"state":"unavailable","names":[],"omittedCount":0})
            );
        }
    }

    #[cfg(not(any(unix, windows)))]
    #[test]
    fn reports_unsupported_instead_of_inventing_health() {
        assert_eq!(
            serde_json::to_value(ConfigSource::fixture(std::path::Path::new(".")).read()).unwrap(),
            json!({"state":"unsupported","workspaceCount":null})
        );
    }
}
