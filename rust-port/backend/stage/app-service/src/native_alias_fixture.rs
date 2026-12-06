//! Shared v7 alias grammar for the sealed native stdio fixture only.
//! The callers pass already captured bytes from the bounded descriptor reader.
//! Names are display metadata, not filesystem authority; this never reads paths.
use serde_json::Value;
use std::io;

pub const INVALID: &str = "Invalid sealed native fixture configuration.";

pub fn validated_aliases(bytes: &[u8]) -> io::Result<Vec<String>> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, INVALID);
    let value: Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if value["version"] != 7 {
        return Err(invalid());
    }
    let aliases = value["workspaces"]
        .as_object()
        .filter(|v| v.len() <= 32)
        .ok_or_else(invalid)?;
    let mut names = Vec::with_capacity(aliases.len());
    for (name, workspace) in aliases {
        if !(1..=80).contains(&name.len())
            || !workspace.is_object()
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
            || matches!(
                name.as_str(),
                "." | ".." | "__proto__" | "constructor" | "prototype"
            )
        {
            return Err(invalid());
        }
        names.push(name.clone());
    }
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Map, json};

    #[test]
    fn validates_the_existing_alias_only_fixture_grammar_without_reading_fields() {
        fn aliases(value: Value) -> io::Result<Vec<String>> {
            validated_aliases(&serde_json::to_vec(&value).unwrap())
        }
        assert_eq!(
            aliases(json!({"version":7,"workspaces":{}})).unwrap(),
            Vec::<String>::new()
        );
        let names = aliases(json!({"version":7,"workspaces":{
            "Sample.Docs-z_1":{"path":"ignored-non-authoritative-path"},
            "SampleLibrary":{"secret":"ignored-non-authoritative-metadata"}
        }}))
        .unwrap();
        assert_eq!(names, ["Sample.Docs-z_1", "SampleLibrary"]);
        let max_alias = "a".repeat(80);
        assert_eq!(
            aliases(json!({"version":7,"workspaces":{&max_alias:{}}})).unwrap(),
            [max_alias]
        );
        let mut cap = Map::new();
        for i in 0..32 {
            cap.insert(format!("Alias_{i}"), json!({}));
        }
        assert_eq!(
            aliases(json!({"version":7,"workspaces":cap}))
                .unwrap()
                .len(),
            32
        );
        cap.insert("Extra".into(), json!({}));
        let long_alias = "b".repeat(81);
        let mut bad = vec![
            json!({"version":7,"workspaces":cap}),
            json!({"version":7,"workspaces":{&long_alias:{}}}),
            json!({"version":7,"workspaces":{"Good":[]}}),
            json!({"version":7,"workspaces":[]}),
            json!({"version":7}),
            json!({"version":6,"workspaces":{}}),
            json!({"version":"7","workspaces":{}}),
        ];
        for name in [
            ".",
            "..",
            "__proto__",
            "constructor",
            "prototype",
            "a/b",
            "!",
            "",
            "é",
        ] {
            bad.push(json!({"version":7,"workspaces":{name:{}}}));
        }
        for value in bad {
            let err = aliases(value).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData);
            assert_eq!(err.to_string(), INVALID);
        }
        assert_eq!(validated_aliases(b"{").unwrap_err().to_string(), INVALID);
    }
}
