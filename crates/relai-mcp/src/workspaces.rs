//! Configured workspace metadata; an exact Read grant filters this catalog.
use crate::{
    embedded::{ConfigHealth, ProjectFileAccess},
    workspace,
};
use serde_json::{Value, json};

pub const URI: &str = "relai://server/workspaces";

/// Local desktop response, intentionally separate from the scoped MCP
/// resource below. No path, repo identity, grants or raw error is serializable.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSummary {
    state: ProjectState,
    file_access: ProjectFileAccess,
    health: ConfigHealth,
    names: Vec<String>,
    omitted_count: usize,
}

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum ProjectState {
    #[cfg(any(unix, windows))]
    Ready,
    #[cfg(any(unix, windows))]
    Missing,
    Unavailable,
    #[cfg(not(any(unix, windows)))]
    Unsupported,
}

impl ProjectSummary {
    fn empty(state: ProjectState, file_access: ProjectFileAccess, health: ConfigHealth) -> Self {
        Self {
            state,
            file_access,
            health,
            names: Vec::new(),
            omitted_count: 0,
        }
    }

    #[cfg(any(unix, windows))]
    pub(crate) fn unavailable() -> Self {
        Self::empty(
            ProjectState::Unavailable,
            ProjectFileAccess::Unavailable,
            ConfigHealth::unavailable(),
        )
    }

    #[cfg(not(any(unix, windows)))]
    pub fn unsupported() -> Self {
        Self::empty(
            ProjectState::Unsupported,
            ProjectFileAccess::Unsupported,
            ConfigHealth::unsupported(),
        )
    }
}

/// Native Projects receives only redacted fields from the shared primary observation.
#[cfg(any(unix, windows))]
pub(crate) fn configured_projects(
    location: &relai_config_domain::ConfigLocation,
) -> ProjectSummary {
    let Ok(summary) = location.configured_project_summary() else {
        return ProjectSummary::unavailable();
    };
    let health = ConfigHealth::from_doctor(summary.health);
    let Some(access) = summary.file_access else {
        return ProjectSummary::empty(ProjectState::Missing, ProjectFileAccess::Missing, health);
    };
    let file_access = access.into();
    match summary.catalog {
        Some(projects) => ProjectSummary {
            state: ProjectState::Ready,
            names: projects.names,
            omitted_count: projects.omitted_count,
            file_access,
            health,
        },
        None => ProjectSummary::empty(ProjectState::Unavailable, file_access, health),
    }
}

pub fn resource() -> Value {
    json!({
        "uri": URI, "name": "Rel.AI MCP Workspaces",
        "description": "Configured and managed workspace aliases with safe metadata.",
        "mimeType": "application/json",
    })
}

// Match the tagged default en-US collation for its configured ASCII alias
// alphabet only. These keys sort display rows after resolution, never requests
// or eligible aliases. Prior display order is retained outside that alphabet.
pub fn sort_release_stdio_workspace_rows(rows: &mut [Value]) {
    fn primary(byte: u8) -> u8 {
        match byte {
            b'_' => 0,
            b'-' => 1,
            b'.' => 2,
            other => other.to_ascii_lowercase(),
        }
    }

    if !rows.iter().all(|row| {
        row["alias"].as_str().is_some_and(|alias| {
            (1..=80).contains(&alias.len())
                && alias
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        })
    }) {
        return;
    }
    rows.sort_by(|left, right| {
        let l = left["alias"].as_str().expect("checked workspace alias");
        let r = right["alias"].as_str().expect("checked workspace alias");
        l.bytes()
            .map(primary)
            .cmp(r.bytes().map(primary))
            // The lower-case form precedes the upper-case form at each first
            // case-only difference, after the entire primary comparison.
            .then_with(|| r.cmp(l))
    });
}

pub fn read(cfg: &Value, scoped_alias: Option<&str>, sort_release: bool) -> Result<Value, String> {
    let mut aliases: Vec<_> = cfg["workspaces"]
        .as_object()
        .into_iter()
        .flat_map(|rows| rows.keys().cloned())
        .collect();
    if let Some(alias) = scoped_alias {
        aliases.retain(|key| key == alias);
    }
    workspace::alias_sort(&mut aliases);
    let mut entries = Vec::with_capacity(aliases.len());
    for alias in aliases {
        let w = workspace::resolve(cfg, &alias).map_err(|cause| {
            cause.as_json()["message"]
                .as_str()
                .unwrap_or("Configured workspace unavailable")
                .to_owned()
        })?;
        entries.push(
            json!({"alias":w.alias,"path":w.root,"repoSlug":w.repo_slug,"context":w.context}),
        );
    }
    if sort_release && scoped_alias.is_none() {
        sort_release_stdio_workspace_rows(&mut entries);
    }
    let mut text = serde_json::to_string_pretty(
        &json!({"ok":true,"count":entries.len(),"workspaces":entries}),
    )
    .expect("valid JSON");
    text.push('\n');
    Ok(json!({"contents":[{"uri":URI,"mimeType":"application/json","text":text}]}))
}

#[cfg(all(test, any(unix, windows)))]
mod project_tests {
    use super::*;

    #[test]
    fn lists_only_bounded_display_names_from_the_owner_checked_primary() {
        use std::fs;
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let location =
            relai_config_domain::ConfigLocation::from_parts(root.clone(), root.clone(), None, None)
                .unwrap();
        let directory = root.join(".rel-ai-mcp");
        let path = directory.join("config.json");
        let checked = || serde_json::to_value(configured_projects(&location)).unwrap();
        assert_eq!(
            checked(),
            json!({"state":"missing","health":{"state":"attention","workspaceCount":0},"fileAccess":{"state":"missing"},"names":[],"omittedCount":0})
        );
        assert!(!directory.exists());

        fs::create_dir(&directory).unwrap();
        fs::write(&path, br#"{"version":7,"workspaces":{}}"#).unwrap();
        assert_eq!(
            checked(),
            json!({"state":"ready","health":{"state":"healthy","workspaceCount":0},"fileAccess":{"state":"off"},"names":[],"omittedCount":0})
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
            json!({"state":"ready","health":{"state":"attention","workspaceCount":4},"fileAccess":{"state":"off"},"names":["app","Build.Api"],"omittedCount":2})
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
            json!({"state":"ready","health":{"state":"attention","workspaceCount":65},"fileAccess":{"state":"off"},"names":expected,"omittedCount":1})
        );

        // Catalog normalization may fail on an unrelated extension. An
        // otherwise readable saved project-access choice remains authoritative.
        fs::write(&path, br#"{"projectAccess":{"directFilesystem":"TRUE"},"extensions":{"sources":[{"unexpected":true}]},"computerControl":{"enabled":true},"telemetry":{"diagnosticsEnabled":true}}"#).unwrap();
        assert_eq!(
            checked(),
            json!({"state":"unavailable","health":{"state":"unavailable","workspaceCount":null},"fileAccess":{"state":"on"},"names":[],"omittedCount":0})
        );

        fs::write(&path, b"{").unwrap();
        fs::write(directory.join("config.json.bak"), &bytes).unwrap();
        assert_eq!(
            checked(),
            json!({"state":"unavailable","health":{"state":"unavailable","workspaceCount":null},"fileAccess":{"state":"unavailable"},"names":[],"omittedCount":0})
        );
        assert_eq!(fs::read(&path).unwrap(), b"{");
        #[cfg(unix)]
        {
            fs::remove_file(&path).unwrap();
            std::os::unix::fs::symlink(directory.join("config.json.bak"), &path).unwrap();
            assert_eq!(
                checked(),
                json!({"state":"unavailable","health":{"state":"unavailable","workspaceCount":null},"fileAccess":{"state":"unavailable"},"names":[],"omittedCount":0})
            );
        }
    }
}
