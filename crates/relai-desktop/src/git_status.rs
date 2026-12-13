//! Desktop presentation of the canonical fixed system Git receipt.
use serde::Serialize;

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub(crate) enum GitStatus {
    #[cfg(any(
        target_os = "macos",
        all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        )
    ))]
    Installed { version: String },
    #[cfg(any(
        target_os = "macos",
        all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        )
    ))]
    Unavailable,
    #[cfg(not(any(
        target_os = "macos",
        all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        )
    )))]
    Unsupported,
}

impl GitStatus {
    pub(crate) fn read() -> Self {
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        {
            match relai_git_system_probe::probe_system_git_version() {
                Some(version) => Self::Installed { version },
                None => Self::Unavailable,
            }
        }
        #[cfg(target_os = "macos")]
        {
            Self::from_developer_probe(relai_git_system_probe::probe_system_git_version(), || {
                eprintln!("[relai-desktop] system Git check completed");
            })
        }
        #[cfg(not(any(
            target_os = "macos",
            all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            )
        )))]
        Self::Unsupported
    }

    #[cfg(target_os = "macos")]
    fn from_developer_probe(version: Option<String>, completed: impl FnOnce()) -> Self {
        let Some(version) = version else {
            return Self::Unavailable;
        };
        completed();
        Self::Installed { version }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, to_value};

    #[cfg(target_os = "macos")]
    #[test]
    fn missing_developer_tools_are_unavailable_and_never_signal_success() {
        let mut completed = 0;
        let unavailable = GitStatus::from_developer_probe(None, || completed += 1);
        assert_eq!(
            to_value(unavailable).unwrap(),
            json!({"state":"unavailable"})
        );
        assert_eq!(completed, 0);
        let installed =
            GitStatus::from_developer_probe(Some("git version 2.39.5".to_owned()), || {
                completed += 1;
            });
        assert_eq!(
            to_value(installed).unwrap(),
            json!({"state":"installed", "version":"git version 2.39.5"})
        );
        assert_eq!(completed, 1);
    }

    #[test]
    fn uses_real_fixed_probe_and_preserves_the_redacted_response() {
        let result = GitStatus::read();
        #[cfg(any(
            target_os = "macos",
            all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            )
        ))]
        match &result {
            GitStatus::Installed { version } => {
                assert!(version.starts_with("git version "));
                assert_eq!(
                    to_value(&result).unwrap(),
                    json!({"state":"installed", "version":version})
                );
            }
            GitStatus::Unavailable => {
                assert_eq!(to_value(&result).unwrap(), json!({"state":"unavailable"}));
            }
        }
        #[cfg(not(any(
            target_os = "macos",
            all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            )
        )))]
        assert_eq!(to_value(&result).unwrap(), json!({"state":"unsupported"}));
    }
}
