//! The caller pins the authorized project skill directory at fd 3. Only a
//! normalized lookup name is sent, never a filesystem path. The helper
//! returns selected document content as data and never interprets it.
use super::{display_workspace, ordinary_frame};
use relai_read_action::call_installed_project_skill;
use serde::Deserialize;
use serde_json::Value;
use std::fs::File;

const RESPONSE_CAP: usize = 4 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Control {
    version: u8,
    mode: String,
    workspace: String,
    name: String,
    max_bytes: usize,
}

impl Control {
    pub(super) fn version_if_well_formed(&self) -> Option<u8> {
        let name = self.name.as_bytes();
        let initial = |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit();
        (self.mode == "projectSkill"
            && display_workspace(&self.workspace)
            && (1000..=512 * 1024).contains(&self.max_bytes)
            && (1..=80).contains(&name.len())
            && initial(&name[0])
            && name.iter().all(|b| initial(b) || b"._-".contains(b)))
        .then_some(self.version)
    }

    pub(super) fn response(self, dir: &File) -> Option<Vec<u8>> {
        if !dir.metadata().ok()?.is_dir() {
            return None;
        }
        // Only an explicitly stable miss allows the parent to consult alternate
        // stock sources. A custody, IO or framing failure never emits JSON null.
        let result =
            match call_installed_project_skill(dir, &self.workspace, &self.name, self.max_bytes)
                .ok()?
            {
                Some(v @ Value::Object(_)) => v,
                None => Value::Null,
                Some(_) => return None,
            };
        ordinary_frame(result, RESPONSE_CAP)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Request, request};
    use serde_json::{Value, json};

    #[test]
    fn only_named_bounded_skill_queries_are_accepted() {
        let f = json!({"version":6,"mode":"projectSkill","workspace":"Project","name":"1-code_review.test","maxBytes":524288});
        let valid = |v: &Value| {
            matches!(
                request(v.to_string().as_bytes()),
                Some(Request::ProjectSkill(_))
            )
        };
        assert!(valid(&f));
        let mut longest = f.clone();
        longest["name"] = json!("z".repeat(80));
        longest["workspace"] = json!("w".repeat(1000));
        assert!(valid(&longest));
        for (k, v) in [
            ("version", json!(7)),
            ("mode", json!("readSkill")),
            ("name", json!("a".repeat(81))),
            ("name", json!("")),
            ("name", json!(".tool")),
            ("name", json!("A-b")),
            ("name", json!("../skill")),
            ("name", json!("a/b")),
            ("name", json!("é")),
            ("name", Value::Null),
            ("maxBytes", json!(999)),
            ("maxBytes", json!(524289)),
            ("maxBytes", json!(1.5)),
            ("workspace", json!("/project")),
            ("path", json!("SKILL.md")),
            ("principal", json!("owner")),
            ("command", json!("no")),
        ] {
            let mut invalid = f.clone();
            invalid[k] = v;
            assert!(!valid(&invalid));
        }
        let duplicate = f.to_string().replace(
            "\"maxBytes\":524288",
            "\"maxBytes\":1000,\"maxBytes\":524288",
        );
        for raw in [
            duplicate,
            r#"[6,"projectSkill","w","name",1000]"#.to_owned(),
            format!("{}{}", f, " ".repeat(8192)),
        ] {
            assert!(request(raw.as_bytes()).is_none());
        }
    }
}
