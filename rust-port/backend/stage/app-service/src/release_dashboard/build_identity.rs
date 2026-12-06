//! Private Rust input identity for the normal Dashboard service.
//! The sealed linker sets the compile-time digest after freezing inputs.
//! It describes an input set, never stock source parity or release status.
use serde_json::{Value, json};
use std::{fmt::Write as _, sync::OnceLock};

pub(super) const PRODUCT_VERSION: &str = "1.3.0";
const PREFIX: &str = "rust-local-";
const DISPLAY_DIGITS: usize = 12;

pub(super) struct LocalBuild {
    build_id: Option<String>,
}

impl LocalBuild {
    fn from_prelink_marker(digest: Option<&str>) -> Self {
        let build_id = digest
            .filter(|s| {
                s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                    && s.bytes().any(|b| b != b'0')
            })
            .map(|s| format!("{PREFIX}{}", &s[..DISPLAY_DIGITS]));
        Self { build_id }
    }

    pub(super) fn current() -> &'static Self {
        static RUNNING: OnceLock<LocalBuild> = OnceLock::new();
        RUNNING.get_or_init(|| Self::from_prelink_marker(option_env!("RELAI_FROZEN_INPUT_SHA256")))
    }

    pub(super) fn display_id(&self) -> Option<&str> {
        self.build_id.as_deref()
    }

    pub(super) fn runtime(&self) -> Value {
        // The released About page consumes buildId. Do not populate its other
        // provenance fields with a coincidental tag, ambient Git or time.
        json!({
            "state": if self.build_id.is_some() {"private-local"} else {"unavailable"},
            "buildId": self.display_id(),
        })
    }

    pub(super) fn diagnostic_application(&self) -> Value {
        // The strict released export already accepts exactly these strings.
        json!({"version":PRODUCT_VERSION,"build":self.display_id().unwrap_or("")})
    }

    pub(super) fn append_diagnostic_text(&self, report: &mut String) {
        let _ = write!(report, "\nVersion: {PRODUCT_VERSION}");
        if let Some(id) = self.display_id() {
            let _ = write!(report, "\nBuild: {id}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_frozen_marker_exposes_only_labeled_short_private_id() {
        let marker = "13579abcdf0123456789abcdef13579abcdef13579abcdef13579abcdef100a1";
        let local = LocalBuild::from_prelink_marker(Some(marker));
        assert_eq!(local.display_id(), Some("rust-local-13579abcdf01"));
        assert_eq!(
            local.runtime(),
            json!({"state":"private-local","buildId":"rust-local-13579abcdf01"})
        );
        assert_eq!(
            local.diagnostic_application(),
            json!({"version":"1.3.0","build":"rust-local-13579abcdf01"})
        );
        let mut report = "report".to_owned();
        local.append_diagnostic_text(&mut report);
        assert_eq!(
            report,
            "report\nVersion: 1.3.0\nBuild: rust-local-13579abcdf01"
        );
        for view in [local.runtime(), local.diagnostic_application()] {
            assert!(!view.to_string().contains(marker));
            assert!(!view.to_string().contains("sourceFingerprint"));
        }
    }

    #[test]
    fn no_guess_at_a_build_when_marker_is_missing_or_invalid() {
        for marker in [
            None,
            Some(""),
            Some("123"),
            Some(&"a".repeat(63)),
            Some(&"a".repeat(65)),
            Some(&"A".repeat(64)),
            Some(&"g".repeat(64)),
            Some(&"0".repeat(64)),
            Some(&format!("{}\n", "a".repeat(63))),
            Some(&format!(" {}", "a".repeat(63))),
            Some(&"à".repeat(32)),
        ] {
            let local = LocalBuild::from_prelink_marker(marker);
            assert_eq!(local.display_id(), None);
            assert_eq!(
                local.runtime(),
                json!({"state":"unavailable","buildId":null})
            );
            assert_eq!(
                local.diagnostic_application(),
                json!({"version":"1.3.0","build":""})
            );
            let mut report = "report".to_owned();
            local.append_diagnostic_text(&mut report);
            assert_eq!(report, "report\nVersion: 1.3.0");
        }
    }
}
