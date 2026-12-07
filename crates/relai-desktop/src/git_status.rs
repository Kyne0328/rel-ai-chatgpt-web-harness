//! Desktop presentation of the canonical fixed system Git receipt.
use serde::Serialize;

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub(crate) enum GitStatus {
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    Installed { version: String },
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    Unavailable,
    #[cfg(not(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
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
        #[cfg(not(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        )))]
        Self::Unsupported
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, to_value};

    #[test]
    fn uses_real_fixed_probe_and_preserves_the_redacted_response() {
        let result = GitStatus::read();
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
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
        #[cfg(not(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        )))]
        assert_eq!(to_value(&result).unwrap(), json!({"state":"unsupported"}));
    }
}
