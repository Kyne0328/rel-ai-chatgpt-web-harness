//! Read-only planning at an existing immutable file-grant boundary.
//! This module accepts a typed, bounded manifest subset and a read callback
//! from ReadGrant. It never opens a path itself, walks a repository, invokes a
//! command, or turns discovery metadata into execution permission.
use crate::validation_plan;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub(crate) const NAME: &str = "relai_preview_validation_plan";
const REFUSED: &str = "Validation preview denied or manifest unavailable.";
const LIMIT: usize = 8;
const MAX_FILE_BYTES: usize = 48 * 1024;
const MAX_INPUT_BYTES: usize = 192 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ManifestKind {
    Npm,
    Presence,
}

struct Manifest<'a> {
    path: &'a str,
    kind: ManifestKind,
}

fn supported(path: &str) -> Option<ManifestKind> {
    if path.is_empty()
        || path.len() > 240
        || path.contains(['\\', ':'])
        || path.chars().any(char::is_control)
    {
        return None;
    }
    let mut parts = path.split('/').peekable();
    let mut depth = 0;
    loop {
        let part = parts.next()?;
        if part.is_empty() || part == "." || part == ".." || part.eq_ignore_ascii_case(".git") {
            return None;
        }
        if parts.peek().is_none() {
            return match part {
                "package.json" => Some(ManifestKind::Npm),
                "Cargo.toml" | "go.mod" | "pubspec.yaml" | "pyproject.toml"
                | "requirements.txt" | "Makefile" => Some(ManifestKind::Presence),
                _ => None,
            };
        }
        depth += 1;
        let key = part.to_ascii_lowercase();
        if depth > 6
            || [
                "node_modules",
                "dist",
                "build",
                "coverage",
                ".next",
                ".nuxt",
                ".turbo",
                ".cache",
                ".relai",
                ".rel-ai",
                "state",
            ]
            .contains(&key.as_str())
            || ["secret", "credential", "token", "private", "keychain"]
                .iter()
                .any(|word| key.contains(word))
        {
            return None;
        }
    }
}

pub(crate) fn tool() -> Value {
    json!({
        "name": NAME,
        "description": "Preview validation checks from up to eight explicitly granted project manifests. No repository scan, impact assessment, command execution, or signed plan.",
        "inputSchema": {
            "type":"object", "required":["workspace","manifestPaths"], "additionalProperties":false,
            "properties": {
                "workspace":{"type":"string"},
                "manifestPaths":{"type":"array","minItems":1,"maxItems":LIMIT,"uniqueItems":true,"items":{"type":"string","maxLength":240}}
            }
        },
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
    })
}

pub(crate) fn call(
    args: &Map<String, Value>,
    workspace: &str,
    granted: &BTreeSet<String>,
    mut read_granted: impl FnMut(&str) -> Result<Vec<u8>, &'static str>,
) -> Result<Value, &'static str> {
    if args
        .keys()
        .any(|key| !matches!(key.as_str(), "workspace" | "manifestPaths"))
        || args.get("workspace").and_then(Value::as_str) != Some(workspace)
    {
        return Err(REFUSED);
    }
    let paths = args
        .get("manifestPaths")
        .and_then(Value::as_array)
        .filter(|v| (1..=LIMIT).contains(&v.len()))
        .ok_or(REFUSED)?;
    let mut manifests = Vec::with_capacity(paths.len());
    let mut seen = BTreeSet::new();
    // Refuse the whole malformed or widened request before opening anything.
    for entry in paths {
        let path = entry
            .as_str()
            .filter(|path| granted.contains(*path) && seen.insert(*path))
            .ok_or(REFUSED)?;
        manifests.push(Manifest {
            path,
            kind: supported(path).ok_or(REFUSED)?,
        });
    }
    manifests.sort_by(|a, b| a.path.encode_utf16().cmp(b.path.encode_utf16()));
    let mut bytes_left = MAX_INPUT_BYTES;
    let mut files = Vec::with_capacity(manifests.len());
    let mut evidence = Vec::with_capacity(manifests.len());
    for manifest in manifests {
        let path = manifest.path;
        let bytes = read_granted(path).map_err(|_| REFUSED)?;
        if bytes.len() > MAX_FILE_BYTES || bytes.len() > bytes_left || bytes.contains(&0) {
            return Err(REFUSED);
        }
        bytes_left -= bytes.len();
        let text = std::str::from_utf8(&bytes).map_err(|_| REFUSED)?;
        match manifest.kind {
            ManifestKind::Npm => {
                // A malformed granted manifest cannot attest a trustworthy
                // absence of checks. Unlike the detached preview, fail closed.
                if !serde_json::from_str::<Value>(text).is_ok_and(|pkg| pkg.is_object()) {
                    return Err(REFUSED);
                }
                files.push(json!({"path":path,"text":text}));
            }
            ManifestKind::Presence => files.push(json!({"path":path})),
        }
        evidence.push(json!({"path":path,"bytes":bytes.len(),"sha256":format!("{:x}",Sha256::digest(&bytes))}));
    }
    let plan = validation_plan::preview(&json!({"files":files})).map_err(|_| REFUSED)?;
    let result = json!({
        "ok":true,"workspace":workspace,"coverage":"explicitManifestGrant",
        "manifestEvidence":evidence,"checks":plan["checks"],"detectedCommands":plan["detectedCommands"],
        "omittedKnownOperationalChecks":plan["omittedKnownOperationalChecks"],
        "completeWorkspaceEvidence":false,"requiresFreshRepositoryEvidence":true,
        "executionAllowed":false,
    });
    Ok(json!({
        "content":[{"type":"text","text":"Manifest-only validation preview. No repository changes were inspected and no checks ran."}],
        "structuredContent":result,"isError":false,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(
        request: &Value,
        allowed: &[&str],
        read: impl FnMut(&str) -> Result<Vec<u8>, &'static str>,
    ) -> Result<Value, &'static str> {
        call(
            request.as_object().unwrap(),
            "repo",
            &allowed.iter().map(|p| p.to_string()).collect(),
            read,
        )
    }

    #[test]
    fn refuses_entire_widened_request_before_opening_a_file() {
        for bad in [
            json!({"workspace":"other","manifestPaths":["package.json"]}),
            json!({"workspace":"repo","manifestPaths":["package.json","not_granted/Cargo.toml"]}),
            json!({"workspace":"repo","manifestPaths":["package.json","src/app.js"]}),
            json!({"workspace":"repo","manifestPaths":["package.json","private/package.json"]}),
            json!({"workspace":"repo","manifestPaths":["package.json","package.json"]}),
            json!({"workspace":"repo","manifestPaths":["package.json"],"run":true}),
        ] {
            assert!(
                ask(
                    &bad,
                    &["package.json", "src/app.js", "private/package.json"],
                    |_| panic!("invalid request may not read any paths")
                )
                .is_err()
            );
        }
    }

    #[test]
    fn incomplete_manifest_set_never_returns_partial_evidence_or_commands() {
        let request = json!({"workspace":"repo","manifestPaths":["Cargo.toml","package.json"]});
        let allowed = ["Cargo.toml", "package.json"];
        for unusable in [
            vec![0, 0xfe],
            b"{partial".to_vec(),
            vec![b' '; MAX_FILE_BYTES + 1],
        ] {
            let response = ask(&request, &allowed, |p| {
                if p == "Cargo.toml" {
                    Ok(vec![])
                } else {
                    Ok(unusable.clone())
                }
            });
            assert_eq!(response, Err(REFUSED));
        }
        let valid=ask(&request,&allowed,|p|if p=="Cargo.toml" {Ok(vec![])} else {
            Ok(br#"{"scripts":{"test":"node fixture.js"},"description":"DO NOT ECHO RAW TEXT"}"#.to_vec())
        }).unwrap();
        assert_eq!(
            valid["structuredContent"]["checks"]["standard"],
            json!(["npm:root:test", "cargo:root:test"])
        );
        assert_eq!(valid["structuredContent"]["executionAllowed"], false);
        assert!(!valid.to_string().contains("DO NOT ECHO RAW TEXT"));
    }
}
