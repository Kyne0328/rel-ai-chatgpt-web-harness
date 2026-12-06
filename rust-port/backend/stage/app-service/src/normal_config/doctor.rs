//! Read-only primary configuration and root-directory health for the local CLI.
//! Do not share the mutating recovery path used by normal load/ensure.
use super::{ConfigLocation, Slot, changed, flag_open, legacy_version};
use serde_json::{Value, json};
use std::{
    fs::{File, Metadata, OpenOptions},
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path},
};

const MAX_WORKSPACES: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
enum DirectoryStatus {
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
                Component::Normal(part) => fd = flag_open(&fd, &super::c_name(part)?, flags)?,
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

fn same_directory(left: &Metadata, right: &Metadata) -> bool {
    left.dev() == right.dev()
        && left.ino() == right.ino()
        && left.uid() == right.uid()
        && left.mode() == right.mode()
}

impl ConfigLocation {
    /// No legacy migration, backup sampling, repair, writer lock, config
    /// initialization, state scan, credential/runtime probe or file contents
    /// in the output. Caller installs no new scope by invoking this.
    pub fn doctor(&self) -> io::Result<Value> {
        let name = self.name()?;
        let directory = match self.directory(false) {
            Ok(dir) => Some(dir),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        let slot = match &directory {
            Some(dir) => dir.read(&name)?,
            None => Slot::Missing,
        };
        let (config, legacy) = match &slot {
            Slot::Valid(_, raw) => (self.normalize(raw)?, legacy_version(raw)),
            Slot::Missing => (self.normalize(&json!({}))?, false),
            Slot::Invalid(_) => return Err(io::Error::other("Invalid primary configuration.")),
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
        let primary_missing = matches!(slot, Slot::Missing);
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
            crate::workspace::alias_sort(&mut aliases);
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
        match (&directory, self.directory(false)) {
            (Some(old), Ok(current))
                if same_directory(&old.0.metadata()?, &current.0.metadata()?) =>
            {
                match &slot {
                    Slot::Missing if current.existing(&name)?.is_none() => {}
                    Slot::Valid(snapshot, _) => current.check(&name, snapshot)?,
                    _ => return Err(changed()),
                }
            }
            (None, Err(e)) if e.kind() == io::ErrorKind::NotFound => {}
            _ => return Err(changed()),
        }
        Ok(json!({
            "ok": !findings.iter().any(|row| row["severity"] == "error"),
            "generatedAt": crate::onboarding::iso_now()?,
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
