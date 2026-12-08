//! When issuing a link, return only a digest and length. Redemption receives
//! the already-validated claim's digest and length, never the token. Both
//! actions operate on fd 3 alone; the host owns claims and namespace rechecks.
use super::VERSION;
use relai_read_action::{ARTIFACT_STALE, inspect_artifact_descriptor, read_artifact_descriptor};
use serde::{Deserialize, Deserializer, Serialize};
use std::fs::File;

const MAX_BYTES: u64 = 4 * 1024 * 1024;
const RESPONSE_CAP: usize = 8 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Control {
    version: u8,
    mode: String,
    action: String,
    bytes: u64,
    #[serde(default, deserialize_with = "digest_if_present")]
    sha256: Option<String>,
}

fn digest_if_present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    // Inspect must omit this field; null is not a digest.
    String::deserialize(d).map(Some)
}

impl Control {
    pub(super) fn version_if_well_formed(&self) -> Option<u8> {
        if self.mode != "artifact" || self.bytes > MAX_BYTES {
            return None;
        }
        match (self.action.as_str(), self.sha256.as_deref()) {
            ("inspect", None) => Some(self.version),
            ("read", Some(h))
                if h.len() == 64
                    && h.bytes()
                        .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)) =>
            {
                Some(self.version)
            }
            _ => None,
        }
    }

    pub(super) fn response(self, file: &File) -> Option<Vec<u8>> {
        #[derive(Serialize)]
        #[serde(untagged)]
        enum Result {
            Artifact {
                bytes: u64,
                sha256: String,
                #[serde(skip_serializing_if = "Option::is_none")]
                blob: Option<String>,
            },
            Stale {
                stale: bool,
            },
        }
        #[derive(Serialize)]
        struct Reply {
            version: u8,
            result: Result,
        }

        let result = match (self.action.as_str(), self.sha256) {
            ("inspect", None) => {
                let r = inspect_artifact_descriptor(file, self.bytes).ok()?;
                Result::Artifact {
                    bytes: r.bytes,
                    sha256: r.sha256,
                    blob: None,
                }
            }
            ("read", Some(h)) => match read_artifact_descriptor(file, self.bytes, &h) {
                Ok(r) => Result::Artifact {
                    bytes: r.bytes,
                    sha256: r.sha256,
                    blob: Some(r.base64),
                },
                Err(ARTIFACT_STALE) => Result::Stale { stale: true },
                Err(_) => return None,
            },
            _ => return None,
        };
        // For the largest admitted file, padded base64 is <5.4 MiB. Keep the
        // explicit independent wire ceiling, and serialize without cloning it.
        let mut out = serde_json::to_vec(&Reply {
            version: VERSION,
            result,
        })
        .ok()?;
        if out.len() >= RESPONSE_CAP {
            return None;
        }
        out.push(b'\n');
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Request, request};
    use serde_json::{Value, json};

    #[test]
    fn only_bounded_exact_inspect_or_digest_checked_read_controls() {
        let inspect = json!({"version":6,"mode":"artifact","action":"inspect","bytes":4194304});
        let read = json!({"version":6,"mode":"artifact","action":"read","bytes":0,"sha256":"a".repeat(64)});
        let accepts = |v: Value| {
            matches!(
                request(v.to_string().as_bytes()),
                Some(Request::Artifact(_))
            )
        };
        assert!(accepts(inspect.clone()));
        assert!(accepts(read.clone()));
        for extra in [
            json!({"sha256":null}),
            json!({"sha256":"a".repeat(64)}),
            json!({"path":"x"}),
            json!({"uri":"x"}),
            json!({"principal":"x"}),
            json!({"mode":"resources/read"}),
            json!({"bytes":4194305}),
            json!({"action":"read"}),
            json!({"version":5}),
        ] {
            let mut v = inspect.clone();
            v.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            assert!(!accepts(v));
        }
        for digest in [
            Value::Null,
            json!("A".repeat(64)),
            json!("aa"),
            json!("g".repeat(64)),
        ] {
            let mut v = read.clone();
            v["sha256"] = digest;
            assert!(!accepts(v));
        }
        for raw in [
            format!("{}{}", read, " ".repeat(256)),
            inspect
                .to_string()
                .replace("\"bytes\":4194304", "\"bytes\":0,\"bytes\":4194304"),
            r#"[6,"artifact","inspect",0]"#.to_owned(),
        ] {
            assert!(request(raw.as_bytes()).is_none());
        }
    }
}
