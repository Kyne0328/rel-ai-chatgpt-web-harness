//! The trusted local stdio host supplies the exact selected directory at fd 3
//! and the effective workspace collection rules. The label is for display:
//! it cannot select the directory and is never reopened by this adapter.
use super::{display_workspace, ordinary_frame, ordinary_label};
use relai_read_action::call_admitted_directory;
use serde::Deserialize;
use std::fs::File;

const RESPONSE_CAP: usize = 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Control {
    version: u8,
    mode: String,
    workspace: String,
    label: String,
    max_entries: usize,
    exclusions: Vec<String>,
}

impl Control {
    pub(super) fn version_if_well_formed(&self) -> Option<u8> {
        (self.mode == "ordinaryDirectory"
            && display_workspace(&self.workspace)
            && ordinary_label(&self.label)
            && (1..=1000).contains(&self.max_entries)
            && self.exclusions.len() <= 512
            && self
                .exclusions
                .iter()
                .all(|rule| rule.len() <= 512 && !rule.contains('\0')))
        .then_some(self.version)
    }

    pub(super) fn response(self, dir: &File) -> Option<Vec<u8>> {
        if !dir.metadata().ok()?.is_dir() {
            return None;
        }
        // The domain returns the complete structured directory result, not a
        // raw list of names to be reassembled or an extra MCP envelope.
        let result = call_admitted_directory(
            &self.workspace,
            &self.label,
            dir,
            self.max_entries,
            &self.exclusions,
        )
        .ok()?;
        ordinary_frame(result, RESPONSE_CAP)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Request, request};
    use serde_json::{Value, json};
    #[test]
    fn exact_scoped_named_directory_control() {
        let frame = json!({"version":6,"mode":"ordinaryDirectory","workspace":"demo","label":"src/docs",
            "maxEntries":1000,"exclusions":["build","**/secret*"]});
        let valid = |v: Value| {
            matches!(
                request(v.to_string().as_bytes()),
                Some(Request::Directory(_))
            )
        };
        assert!(valid(frame.clone()));
        for (k, v) in [
            ("mode", json!("list")),
            ("version", json!(7)),
            ("maxEntries", json!(0)),
            ("maxEntries", json!(1001)),
            ("maxEntries", json!(1.5)),
            ("workspace", json!("/tmp")),
            ("label", json!(".")),
            ("label", json!("dir/..")),
            ("label", json!(".git")),
            ("root", json!("/tmp/x")),
            ("fd", json!(9)),
            ("principal", json!("user")),
            ("exclusions", Value::Null),
            ("exclusions", json!([true])),
            ("exclusions", json!(["x".repeat(513)])),
            ("exclusions", json!(["a\u{0000}b"])),
            ("exclusions", json!(vec!["x"; 513])),
        ] {
            let mut f = frame.clone();
            f[k] = v;
            assert!(!valid(f));
        }
        let mut missing = frame.clone();
        missing.as_object_mut().unwrap().remove("exclusions");
        assert!(!valid(missing));
        let duplicate = frame.to_string().replace(
            "\"label\":\"src/docs\"",
            "\"label\":\"src/docs\",\"label\":\"elsewhere\"",
        );
        assert!(request(duplicate.as_bytes()).is_none());
        assert!(request(format!("{}{}", frame, " ".repeat(8192)).as_bytes()).is_none());
    }
}
