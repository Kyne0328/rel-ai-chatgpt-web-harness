use std::path::{Component, Path, PathBuf};

const SYSTEM_ROOTS: &[&str] = &[
    "Windows",
    "Program Files",
    "Program Files (x86)",
    "Users",
    "etc",
    "usr",
    "bin",
    "sbin",
    "var",
    "tmp",
    "home",
    "System",
    "Library",
    "Applications",
];

/// Normalize a candidate as a path, without resolving symlinks or granting access.
/// Actual operations must use a separate, canonical containment check.
pub fn lexical_absolute(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                let _ = out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub fn workspace_root(raw: &str, label: &str) -> Result<PathBuf, String> {
    let text = raw.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if text.is_empty() {
        return Err(format!("{label} is required."));
    }
    let path = Path::new(text);
    if !path.is_absolute() {
        return Err(format!("{label} must be absolute."));
    }
    let resolved = lexical_absolute(path);
    let root = resolved.ancestors().last().unwrap_or(&resolved);
    let key = |p: &Path| {
        let value = p.to_string_lossy();
        let trimmed = value.trim_end_matches(['/', '\\']);
        if trimmed.is_empty() {
            value.to_lowercase()
        } else {
            trimmed.to_lowercase()
        }
    };
    let normalized = key(&resolved);
    if normalized == key(root)
        || SYSTEM_ROOTS
            .iter()
            .any(|name| normalized == key(&root.join(name)))
    {
        return Err(format!(
            "Unsafe workspace path refused: {}. Choose a project directory, not a system root.",
            resolved.display()
        ));
    }
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn lexical_normalization_and_protected_roots() {
        assert_eq!(
            workspace_root(" /tmp/a/../b/ ", "Workspace path").unwrap(),
            Path::new("/tmp/b")
        );
        for unsafe_root in ["/", "/usr/", "/USERS", "/tmp/x/..", "/../../etc"] {
            assert!(
                workspace_root(unsafe_root, "Workspace path")
                    .unwrap_err()
                    .contains("Unsafe workspace")
            );
        }
        assert_eq!(
            workspace_root("repo", "Project").unwrap_err(),
            "Project must be absolute."
        );
        assert_eq!(
            workspace_root("  ", "Project").unwrap_err(),
            "Project is required."
        );
    }
}

pub mod config;

pub mod protocol;

pub mod workspace;

#[cfg(target_os = "linux")]
mod workspace_profile_resource;

pub mod http;
pub mod mcp;
#[cfg(target_os = "linux")]
#[path = "release_dashboard/repository_lane.rs"]
pub mod repository_lane;

pub mod git_status;

pub mod git_observation;

#[cfg(unix)]
pub mod onboarding;

pub mod history_events;

pub mod history_tasks;

pub mod repo_read;

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub mod process_runtime;

// Internal projection only. There is no configured owner or runtime caller.
#[allow(dead_code)]
mod process_list_projection;

// Internal lifecycle fold only; no trusted event publisher is attached.
#[allow(dead_code)]
mod process_roster_lifecycle;

// Pure scoped projection; neither an owner custodian nor an MCP route.
mod owned_tidy_projection;

#[cfg(unix)]
pub mod history_upgrade;

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub mod git_fixture;

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub mod repository_review_preview;

pub mod history_activity;

#[cfg(unix)]
pub mod setup_http;

#[cfg(unix)]
pub mod history_retention;

pub mod edit_plan;

#[cfg(unix)]
pub mod history_report;

pub mod validation_plan;

pub mod manual_task;

#[cfg(unix)]
pub mod connection_fixture;

#[cfg(unix)]
pub mod connection_upgrade;

#[cfg(target_os = "linux")]
pub mod validation_read;

#[cfg(unix)]
pub mod workspace_registry;

pub mod validation_receipt;

#[cfg(unix)]
pub mod workspace_registry_http;

pub mod workspace_policy_preview;

#[cfg(unix)]
pub mod desktop_fixture_summary;

// Shared bounded syntax code has no public raw fixture input in the released
// symbol-only build. Keep the old preview API explicitly behind its own gate.
#[cfg(any(
    feature = "inspect-preview",
    all(target_os = "linux", feature = "released-rust-symbol")
))]
#[path = "inspect_preview.rs"]
mod inspect_syntax;

#[cfg(feature = "inspect-preview")]
pub mod inspect_preview {
    pub(crate) use crate::inspect_syntax::granted_outline;
    pub use crate::inspect_syntax::{MAX_FRAME, preview};
}

#[cfg(unix)]
pub mod connection_evidence;

#[cfg(all(target_os = "linux", feature = "inspect-preview"))]
pub mod inspect_read;

#[cfg(feature = "inspect-preview")]
pub mod symbol_preview;

pub mod desktop_runtime_replay;

pub mod desktop_startup_preview;

#[cfg(all(target_os = "linux", feature = "inspect-preview"))]
pub mod symbol_read;

pub mod dashboard_selection_preview;

#[cfg(any(feature = "inspect-preview", feature = "architecture-scope-preview"))]
pub mod source_metadata_preview;

#[cfg(all(target_os = "linux", feature = "inspect-preview"))]
pub mod source_metadata_read;

pub mod service_start_options_preview;

#[cfg(unix)]
pub mod native_fixture_start;

#[cfg(unix)]
pub mod native_setup_start;

#[cfg(unix)]
pub mod native_config_revision;

#[cfg(unix)]
mod setup_config_start;

#[cfg(unix)]
pub mod history_session;

#[cfg(unix)]
pub mod history_validation;

#[cfg(unix)]
pub mod history_list_search;

#[cfg(unix)]
pub mod history_import_status;

#[cfg(unix)]
pub mod history_sample_prepare;

#[cfg(all(target_os = "linux", feature = "search-context-preview"))]
mod search_context_read;

#[cfg(all(target_os = "linux", feature = "large-range-preview"))]
mod large_range_read;

#[cfg(target_os = "linux")]
mod large_range_scan;

#[cfg(all(target_os = "linux", feature = "edit-recovery-preview"))]
mod edit_recovery;

#[cfg(all(target_os = "linux", feature = "architecture-scope-preview"))]
mod architecture_scope;

#[cfg(all(target_os = "linux", feature = "released-rust-references"))]
mod released_architecture;

#[cfg(all(target_os = "linux", feature = "released-rust-references"))]
mod released_import_impact;

#[cfg(all(target_os = "linux", feature = "released-rust-references"))]
mod released_grant_review;

#[cfg(all(target_os = "linux", feature = "released-rust-references"))]
mod released_qualified_rust;

#[cfg(all(target_os = "linux", feature = "released-rust-references"))]
mod released_symbol_search;

#[cfg(all(target_os = "linux", feature = "released-rust-references"))]
mod released_related_export;

#[cfg(all(
    target_os = "linux",
    any(
        feature = "typescript-declaration-preview",
        feature = "inspect-preview",
        feature = "released-rust-symbol"
    )
))]
#[cfg_attr(not(feature = "typescript-declaration-preview"), allow(dead_code))]
mod typescript_declaration_preview;

#[cfg(unix)]
pub mod normal_config;

#[cfg(unix)]
pub mod dashboard_history;

pub mod release_work;

#[cfg(target_os = "linux")]
mod released_read;

#[cfg(target_os = "linux")]
mod released_snapshot;

#[cfg(target_os = "linux")]
mod released_search;
#[cfg(target_os = "linux")]
mod released_search_batch;
#[cfg(target_os = "linux")]
mod released_search_context;
#[cfg(target_os = "linux")]
mod search_context_ranges;

#[cfg(target_os = "linux")]
mod released_search_casefold;

#[cfg(all(
    target_os = "linux",
    any(feature = "inspect-preview", feature = "released-rust-symbol")
))]
mod released_symbol;

#[cfg(all(target_os = "linux", feature = "released-rust-references"))]
mod released_references;

#[cfg(target_os = "linux")]
pub mod released_work_session;

#[cfg(unix)]
mod released_task_files;

#[cfg(target_os = "linux")]
mod owner_intake;

#[cfg(target_os = "linux")]
mod managed_edit_scope;

#[cfg(target_os = "linux")]
mod managed_edit_session;

#[cfg(target_os = "linux")]
mod released_owned_exact_edit;

#[cfg(target_os = "linux")]
mod managed_tracked_index;

#[cfg(target_os = "linux")]
mod released_exact_edit_intake;

#[cfg(target_os = "linux")]
pub mod owned_edit_stdio;

#[cfg(target_os = "linux")]
mod managed_edit_receipt;

#[cfg(target_os = "linux")]
mod owner_review_admission;

#[cfg(target_os = "linux")]
mod default_loose_abbrev;

#[cfg(target_os = "linux")]
mod owned_review_session;

#[cfg(target_os = "linux")]
mod managed_live_tracked_blob;

#[cfg(target_os = "linux")]
mod released_owned_exact_diff;

#[cfg(target_os = "linux")]
pub mod owned_review_stdio;

#[cfg(target_os = "linux")]
mod owner_restore_admission;

#[cfg(target_os = "linux")]
mod owned_index_restore_session;

#[cfg(target_os = "linux")]
pub mod owned_index_restore_stdio;

#[cfg(target_os = "linux")]
mod released_owned_review_replay;

#[cfg(target_os = "linux")]
pub mod owned_review_replay_stdio;
