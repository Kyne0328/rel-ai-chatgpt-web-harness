//! Bounded line windows from one explicitly granted large UTF-8 file.
//! The caller owns a single stable descriptor. The stream scans all of it
//! for the whole-file SHA-256 and line count without materializing it.
pub(crate) use crate::large_range_scan::{MAX_FILE_BYTES, scan};
use crate::large_range_scan::{Observation, Window};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

pub(crate) const NAME: &str = "relai_preview_read_large_range";
const MAX_PATH_BYTES: usize = 240;
const MAX_LINE_INDEX: u64 = 10_000_000;
const MAX_WINDOW_LINES: u64 = 256;
const MAX_RETURN_BYTES: usize = 16 * 1024;
const MAX_REPLY_BYTES: usize = 48 * 1024;
const REFUSED: &str = "Large range denied or stable granted text unavailable.";

pub(crate) fn tool() -> Value {
    json!({
        "name":NAME,
        "description":"Read one explicit inclusive line window from one exact granted UTF-8 file larger than 96 KiB, capped at 2 MiB. Scans the entire granted file for SHA-256 and line count, returns only the window, and never lists directories.",
        "inputSchema":{"type":"object","additionalProperties":false,"required":["workspace","path","startLine","endLine"],
            "properties":{
                "workspace":{"type":"string"},"path":{"type":"string","minLength":1,"maxLength":MAX_PATH_BYTES},
                "startLine":{"type":"integer","minimum":1,"maximum":MAX_LINE_INDEX},
                "endLine":{"type":"integer","minimum":1,"maximum":MAX_LINE_INDEX},
                "maxBytes":{"type":"integer","minimum":1000,"maximum":MAX_RETURN_BYTES,"default":8192}
            }
        },
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
    })
}

// Narrow startup grant admission plus release-style sensitive path exclusions.
// This does not attempt to classify data embedded in an ordinary text file.
fn ordinary_path(path: &str) -> bool {
    if path.is_empty()
        || path.len() > MAX_PATH_BYTES
        || path.contains(['\\', ':'])
        || path.chars().any(char::is_control)
    {
        return false;
    }
    let name = path.to_lowercase();
    let leaf = name.rsplit('/').next().unwrap_or_default();
    !name.split('/').any(|segment| {
        matches!(
            segment,
            "" | "."
                | ".."
                | ".git"
                | ".ssh"
                | ".aws"
                | ".azure"
                | ".kube"
                | "secret"
                | "secrets"
                | "credential"
                | "credentials"
        )
    }) && !name.contains("gcloud/credentials")
        && leaf != ".env"
        && !leaf.starts_with(".env.")
        && !leaf.starts_with(".env-")
        && ![
            "id_rsa",
            "id_ed25519",
            ".npmrc",
            ".pypirc",
            ".netrc",
            "kubeconfig",
        ]
        .contains(&leaf)
        && ![".pem", ".key", ".p12", ".pfx"]
            .iter()
            .any(|suffix| leaf.ends_with(suffix))
        && !["secret.", "secrets.", "credential.", "credentials."]
            .iter()
            .any(|prefix| leaf.starts_with(prefix))
        && !(leaf.ends_with(".json")
            && (leaf.starts_with("firebase-adminsdk") || leaf.starts_with("service-account")))
}

impl Window {
    fn from_args(args: &Map<String, Value>) -> Option<Self> {
        let position = |name| {
            args.get(name)?
                .as_u64()
                .filter(|n| (1..=MAX_LINE_INDEX).contains(n))
        };
        let start = position("startLine")?;
        let end = position("endLine")?;
        if end < start || end - start >= MAX_WINDOW_LINES {
            return None;
        }
        let bytes = match args.get("maxBytes") {
            None => 8192,
            Some(value) => usize::try_from(value.as_u64()?)
                .ok()
                .filter(|n| (1000..=MAX_RETURN_BYTES).contains(n))?,
        };
        Some(Self { start, end, bytes })
    }
}

pub(crate) fn call(
    args: &Map<String, Value>,
    workspace: &str,
    granted: &BTreeSet<String>,
    read: impl FnOnce(&str, Window) -> Result<Observation, &'static str>,
) -> Result<Value, &'static str> {
    if args.get("workspace").and_then(Value::as_str) != Some(workspace)
        || args.keys().any(|key| {
            !matches!(
                key.as_str(),
                "workspace" | "path" | "startLine" | "endLine" | "maxBytes"
            )
        })
    {
        return Err(REFUSED);
    }
    let window = Window::from_args(args).ok_or(REFUSED)?;
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .filter(|p| granted.contains(*p) && ordinary_path(p))
        .ok_or(REFUSED)?;
    let observation = read(path, window).map_err(|_| REFUSED)?;
    let end = window.end.min(observation.lines);
    let shown_end = if window.start <= end {
        end
    } else {
        window.start - 1
    };
    let mut body = json!({
        "type":"file","workspace":workspace,"scope":"explicitFileGrant","path":path,
        "sha256":observation.sha,"bytes":observation.bytes,"returnedBytes":observation.selected.len(),
        "lineCount":observation.lines,"truncated":observation.truncated,"content":observation.selected,
        "lineRange":{"startLine":window.start,"endLine":shown_end,"totalLines":observation.lines},
        "wholeFileReadForDigest":true,"wholeFileBuffered":false
    });
    if observation.truncated {
        body["hint"] = json!("Content truncated. Request a smaller line window.");
    }
    let reply = json!({"content":[{"type":"text","text":"One bounded granted file window. The digest covers the whole file."}],
        "structuredContent":body,"isError":false});
    if serde_json::to_vec(&reply).map_err(|_| REFUSED)?.len() > MAX_REPLY_BYTES {
        return Err(REFUSED);
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    const LEGACY_MAX_BYTES: u64 = 96 * 1024;
    const CHUNK_BYTES: usize = 16 * 1024;

    fn window() -> Window {
        Window {
            start: 2,
            end: 2,
            bytes: 1000,
        }
    }
    fn sample() -> Vec<u8> {
        let mut bytes = vec![b'a'; CHUNK_BYTES - 1];
        bytes.extend_from_slice("雪\r\nselected 🦀\r\n".as_bytes());
        bytes.resize((LEGACY_MAX_BYTES + 1) as usize, b'z');
        bytes
    }

    #[test]
    fn chunked_utf8_uses_current_full_document_digest_but_only_selected_lines() {
        let input = sample();
        let record = scan(&mut input.as_slice(), input.len() as u64, window()).unwrap();
        assert_eq!(record.selected, "selected 🦀\r\n");
        assert_eq!(record.lines, 3);
        assert_eq!(record.sha, format!("{:x}", Sha256::digest(&input)));
        assert!(!record.truncated);
    }

    #[test]
    fn scope_options_and_known_sensitive_paths_are_checked_before_opening() {
        let grant = [
            ".env",
            "src/file.rs",
            "private/.aws/data",
            "service-account-test.json",
        ]
        .map(str::to_owned)
        .into();
        for request in [
            json!({"workspace":"repo","path":"src/other.rs","startLine":2,"endLine":2}),
            json!({"workspace":"repo","path":".env","startLine":2,"endLine":2}),
            json!({"workspace":"repo","path":"private/.aws/data","startLine":2,"endLine":2}),
            json!({"workspace":"repo","path":"service-account-test.json","startLine":2,"endLine":2}),
            json!({"workspace":"repo","path":"src/file.rs","startLine":2,"endLine":258}),
            json!({"workspace":"repo","path":"src/file.rs","startLine":2,"endLine":1}),
            json!({"workspace":"repo","path":"src/file.rs","startLine":2,"endLine":2,"glob":"**"}),
        ] {
            assert_eq!(
                call(request.as_object().unwrap(), "repo", &grant, |_, _| panic!(
                    "must not open"
                )),
                Err(REFUSED)
            );
        }
    }

    #[test]
    fn refused_whole_file_does_not_return_a_valid_prefix() {
        let mut bad = sample();
        *bad.last_mut().unwrap() = 0xff;
        assert!(scan(&mut bad.as_slice(), bad.len() as u64, window()).is_err());
        let good = sample();
        assert!(scan(&mut good.as_slice(), good.len() as u64 + 1, window()).is_err());
        assert!(scan(&mut good.as_slice(), good.len() as u64 - 1, window()).is_err());
        assert!(scan(&mut good.as_slice(), MAX_FILE_BYTES + 1, window()).is_err());
    }
}
