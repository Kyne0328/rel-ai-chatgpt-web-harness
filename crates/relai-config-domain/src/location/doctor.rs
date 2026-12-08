//! Read-only primary configuration and root-directory health for the local CLI.
//! Do not share the mutating recovery path used by normal load/ensure.
#[cfg(windows)]
use super::windows::{Observation, directory_status};
use super::{ConfigLocation, legacy_version};
#[cfg(unix)]
use crate::storage::{Slot, c_name, changed, open_child_directory};
use serde_json::{Value, json};
use std::io;
#[cfg(unix)]
use std::{
    fs::{File, Metadata, OpenOptions},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path},
};

const MAX_WORKSPACES: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DirectoryStatus {
    Present,
    Missing,
    NotDirectory,
    Unavailable,
}

impl DirectoryStatus {
    fn code(self) -> &'static str {
        match self {
            Self::Present => "present",
            Self::Missing => "missing",
            Self::NotDirectory => "not_directory",
            Self::Unavailable => "unavailable",
        }
    }
}

// Check directory identity/type only. Do not enumerate entries, follow symlink
// components, read contained files, or infer writability/mutation authority.
#[cfg(unix)]
fn directory_status(path: &Path) -> DirectoryStatus {
    let check = || -> io::Result<()> {
        #[cfg(target_os = "linux")]
        const ACCESS: libc::c_int = libc::O_PATH;
        #[cfg(not(target_os = "linux"))]
        const ACCESS: libc::c_int = libc::O_RDONLY;
        let flags = ACCESS | libc::O_DIRECTORY;
        let mut fd: File = OpenOptions::new()
            .read(true)
            .custom_flags(flags | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open("/")?;
        for component in path.components() {
            match component {
                Component::RootDir => {}
                Component::Normal(part) => fd = open_child_directory(&fd, &c_name(part)?, flags)?,
                _ => return Err(io::Error::other("Invalid directory observation.")),
            }
        }
        Ok(())
    };
    if !path.is_absolute() {
        return DirectoryStatus::Unavailable;
    }
    match check() {
        Ok(()) => DirectoryStatus::Present,
        Err(e) if e.kind() == io::ErrorKind::NotFound => DirectoryStatus::Missing,
        Err(e) if e.raw_os_error() == Some(libc::ENOTDIR) => DirectoryStatus::NotDirectory,
        Err(_) => DirectoryStatus::Unavailable,
    }
}

#[cfg(unix)]
fn same_directory(left: &Metadata, right: &Metadata) -> bool {
    left.dev() == right.dev()
        && left.ino() == right.ino()
        && left.uid() == right.uid()
        && left.mode() == right.mode()
}

fn finding_key(row: &Value) -> (u8, u64, &str) {
    let severity = match row["severity"].as_str() {
        Some("error") => 0,
        Some("warning") => 1,
        _ => 2,
    };
    (
        severity,
        row["workspaceIndex"].as_u64().unwrap_or(0),
        row["code"].as_str().unwrap_or(""),
    )
}

fn order_findings(findings: &mut [Value]) {
    // Released Doctor reports errors first, then configuration before
    // workspace findings. Keep sanitized workspace indices rather than
    // exposing aliases, and only sort the facts already observed.
    findings.sort_by(|left, right| finding_key(left).cmp(&finding_key(right)));
}

/// A bounded, display-only collection for the authorized local Projects page.
/// It deliberately has no path, project grants, or readiness fields.
pub struct ConfiguredProjectNames {
    pub names: Vec<String>,
    pub omitted_count: usize,
}

/// One stable observation for the Projects page. A malformed workspace map
/// does not hide a readable saved file-access choice.
pub struct ConfiguredProjectSummary {
    pub catalog: Option<ConfiguredProjectNames>,
    pub file_access: bool,
}

/// Saved policy choices, not evidence that a runtime feature is active.
#[derive(Debug, PartialEq, Eq)]
pub struct PrivacyPreferences {
    pub project_file_access: bool,
    pub direct_filesystem: Option<bool>,
    pub computer_control: Option<bool>,
    pub diagnostic_telemetry: Option<bool>,
}

fn supports_project_display(name: &str) -> bool {
    // Match the existing Add Project display-name grammar. Imported aliases
    // can contain arbitrary paths or control characters; don't display them.
    (1..=80).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

impl ConfigLocation {
    /// Read saved policy choices from a verified primary, including the normalized project setting.
    /// A missing primary is different from a saved false value.
    pub fn configured_privacy_preferences(&self) -> io::Result<Option<PrivacyPreferences>> {
        let snapshot = Observation::read(self)?;
        let result = if let Some(raw) = snapshot.raw()? {
            Some(PrivacyPreferences {
                project_file_access: crate::config::project_file_access(raw),
                direct_filesystem: raw
                    .pointer("/projectAccess/directFilesystem")
                    .and_then(Value::as_bool),
                computer_control: raw
                    .pointer("/computerControl/enabled")
                    .and_then(Value::as_bool),
                diagnostic_telemetry: raw
                    .pointer("/telemetry/diagnosticsEnabled")
                    .and_then(Value::as_bool),
            })
        } else {
            None
        };
        snapshot.verify(self)?;
        Ok(result)
    }

    /// Resolve only a configured primary directory, from an owner-checked, stable
    /// snapshot. Neither the dashboard nor a secondary source chooses a path.
    pub fn project_folder_for_desktop(
        &self,
        alias: &str,
    ) -> io::Result<Option<std::path::PathBuf>> {
        if !supports_project_display(alias) {
            return Ok(None);
        }
        let observed = Observation::read(self)?;
        let mut result = None;
        if let Some(raw) = observed.raw()? {
            let normalized = self.normalize(raw)?;
            if let Some(project) = normalized["workspaces"].get(alias) {
                let path = project["path"]
                    .as_str()
                    .and_then(|value| crate::workspace_root(value, "Configured project").ok())
                    .ok_or_else(|| io::Error::other("Project folder unavailable."))?;
                // Reject network-style spellings on every platform, including
                // on Unix where path normalization would collapse a leading //.
                if project["path"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("//") || s.starts_with(r"\"))
                    || directory_status(&path) != DirectoryStatus::Present
                {
                    return Err(io::Error::other("Project folder unavailable."));
                }
                result = Some(path);
            }
        }
        observed.verify(self)?;
        Ok(result)
    }

    /// Reads the same owner-checked, stable primary file as Doctor. Unlike
    /// Doctor this local view returns names, but does not probe project roots
    /// or state paths, fall back to a backup, or create or repair anything.
    pub fn configured_project_summary(&self) -> io::Result<Option<ConfiguredProjectSummary>> {
        let observed = Observation::read(self)?;
        let result = if let Some(raw) = observed.raw()? {
            let catalog = self.normalize(raw).ok().map(|config| {
                let configured = config["workspaces"]
                    .as_object()
                    .expect("normalized workspace map");
                let mut names = configured
                    .keys()
                    .filter(|name| supports_project_display(name))
                    .cloned()
                    .collect::<Vec<_>>();
                crate::alias_sort(&mut names);
                names.truncate(MAX_WORKSPACES);
                ConfiguredProjectNames {
                    omitted_count: configured.len() - names.len(),
                    names,
                }
            });
            Some(ConfiguredProjectSummary {
                catalog,
                file_access: crate::config::project_file_access(raw),
            })
        } else {
            None
        };
        observed.verify(self)?;
        Ok(result)
    }

    /// No legacy migration, backup sampling, repair, writer lock, config
    /// initialization, state scan, credential/runtime probe or file contents
    /// in the output. Caller installs no new scope by invoking this.
    pub fn doctor(&self) -> io::Result<Value> {
        let observed = Observation::read(self)?;
        let raw = observed.raw()?;
        let (config, legacy) = match raw {
            Some(raw) => (self.normalize(raw)?, legacy_version(raw)),
            None => (self.normalize(&json!({}))?, false),
        };

        let mut findings = Vec::new();
        let state_dir = self.state_dir(&config);
        let state = directory_status(&crate::lexical_absolute(&if state_dir.is_absolute() {
            state_dir
        } else {
            self.cwd.join(state_dir)
        }));
        match state {
            DirectoryStatus::Present => {}
            DirectoryStatus::Missing => findings.push(json!({"severity": "warning",
                "code": "stateDir_not_found", "message": "The configured state directory was not found."})),
            DirectoryStatus::NotDirectory => findings.push(json!({"severity": "error",
                "code": "stateDir_not_directory", "message": "The configured state location is not a directly accessible directory."})),
            DirectoryStatus::Unavailable => findings.push(json!({"severity": "error",
                "code": "stateDir_stat_failed", "message": "The configured state directory could not be checked."})),
        }
        let primary_missing = raw.is_none();
        if primary_missing {
            findings.push(json!({"severity": "error", "code": "config_missing",
                "message": "The primary configuration file was not found."}));
        } else if legacy {
            findings.push(json!({"severity": "warning", "code": "config_legacy",
                "message": "The primary configuration was normalized in memory. Its saved version was not updated."}));
        }

        let configured = config["workspaces"]
            .as_object()
            .expect("normalized workspace map");
        let mut workspaces = Vec::new();
        let within_limit = configured.len() <= MAX_WORKSPACES;
        if within_limit {
            let mut aliases = configured.keys().cloned().collect::<Vec<_>>();
            crate::alias_sort(&mut aliases);
            for (index, key) in aliases.iter().enumerate() {
                let index = index + 1;
                let root = configured[key]["path"]
                    .as_str()
                    .and_then(|raw| crate::workspace_root(raw, "Configured project").ok());
                let ok = root
                    .as_deref()
                    .is_some_and(|path| directory_status(path) == DirectoryStatus::Present);
                // Even a syntactically simple configured alias can hold a secret.
                // Use the one-based position in configured alias order instead.
                workspaces.push(json!({"workspaceIndex": index, "ok": ok}));
                if !ok {
                    findings.push(json!({"severity": "error", "code": "workspace_unavailable",
                        "workspaceIndex": index,
                        "message": "The configured project root is unavailable or outside the supported directory checks."}));
                }
            }
        } else {
            findings.push(json!({"severity": "error", "code": "workspace_check_limit",
                "message": "There are too many configured project roots for this bounded check. No project roots were checked."}));
        }

        // Confirm the absolute selection still identifies the same primary scope.
        // An unrelated concurrent replacement must not receive our report.
        observed.verify(self)?;
        order_findings(&mut findings);
        Ok(json!({
            "ok": !findings.iter().any(|row| row["severity"] == "error"),
            "generatedAt": crate::iso_now()?,
            "scope": "local_configuration_and_directory_metadata_only",
            "checks": {
                "config": if primary_missing {"missing"} else if legacy {"legacy"} else {"readable"},
                "stateDir": state.code(),
                "workspaceRoots": if within_limit {"checked"} else {"not_checked_limit"},
                "mutationSafety": "not_checked",
                "serviceRuntime": "not_checked",
            },
            "workspaces": workspaces,
            "counts": {
                "workspaces": configured.len(),
                "workspacesChecked": workspaces.len(),
                "findings": findings.len(),
            },
            "findings": findings,
        }))
    }
}

#[cfg(unix)]
struct Observation {
    directory: Option<super::Directory>,
    slot: Slot,
}

#[cfg(unix)]
impl Observation {
    fn read(location: &ConfigLocation) -> io::Result<Self> {
        let directory = match location.directory() {
            Ok(dir) => Some(dir),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        let slot = match &directory {
            Some(dir) => dir.read(&location.name()?)?,
            None => Slot::Missing,
        };
        Ok(Self { directory, slot })
    }

    fn raw(&self) -> io::Result<Option<&Value>> {
        match &self.slot {
            Slot::Valid(_, raw) => Ok(Some(raw)),
            Slot::Missing => Ok(None),
            Slot::Invalid(_) => Err(io::Error::other("Invalid primary configuration.")),
        }
    }

    fn verify(&self, location: &ConfigLocation) -> io::Result<()> {
        let name = location.name()?;
        match (&self.directory, location.directory()) {
            (Some(old), Ok(current))
                if same_directory(&old.0.metadata()?, &current.0.metadata()?) =>
            {
                match &self.slot {
                    Slot::Missing if current.existing(&name)?.is_none() => Ok(()),
                    Slot::Valid(snapshot, _) => current.check(&name, snapshot),
                    _ => Err(changed()),
                }
            }
            (None, Err(e)) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            _ => Err(changed()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doctor_prioritizes_errors_without_rewriting_observations() {
        let state = json!({"severity":"warning","code":"stateDir_not_found"});
        let alpha = json!({"severity":"error","code":"workspace_unavailable","workspaceIndex":2});
        let bravo = json!({"severity":"error","code":"workspace_unavailable","workspaceIndex":10});
        let config = json!({"severity":"error","code":"config_missing"});
        let mut actual = vec![state.clone(), bravo.clone(), config.clone(), alpha.clone()];
        order_findings(&mut actual);
        assert_eq!(actual, [config, alpha, bravo, state]);
    }
}
