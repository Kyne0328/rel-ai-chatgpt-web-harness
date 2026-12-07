//! The host admits workspace, checkpoint and package before starting this helper.
//! The replay data channel is an anonymous local socketpair, never a file path.
use super::{
    RESPONSE_CAP, VERSION,
    inherited_data::{admitted_stream, read_exact_end},
};
use relai_review_replay::{ReplayError, verify_and_project};
use serde::Deserialize;
use std::io::Read;

const METADATA_CAP: usize = 1024;
const PAYLOAD_CAP: usize = 120 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Request {
    pub(super) version: u8,
    mode: Mode,
    metadata_bytes: usize,
    payload_bytes: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Mode {
    Replay,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Metadata {
    expected_sha256: String,
    requested_id: String,
    created_at: String,
    workspace_key: String,
    record_workspace_key: String,
}

fn valid_workspace_key(key: &str) -> bool {
    key.len() == 32
        && key
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn project(input: impl Read, m: usize, n: usize) -> Option<Vec<u8>> {
    if !(1..=METADATA_CAP).contains(&m) || !(1..=PAYLOAD_CAP).contains(&n) {
        return None;
    }
    let total = m.checked_add(n)?;
    let bytes = read_exact_end(input, total)?;
    let (header, payload) = bytes.split_at(m);
    let meta: Metadata = serde_json::from_slice(header).ok()?;
    // Consistency only. Equal opaque keys do not authenticate an artifact or grant access.
    if !valid_workspace_key(&meta.workspace_key) || meta.record_workspace_key != meta.workspace_key
    {
        return None;
    }
    let receipt = match verify_and_project(
        payload,
        &meta.expected_sha256,
        &meta.requested_id,
        &meta.created_at,
    ) {
        Ok(bytes) => bytes,
        Err(ReplayError::IntegrityMismatch) => return Some(
            format!(
                "{{\"version\":{VERSION},\"mode\":\"replay\",\"error\":\"integrityMismatch\"}}\n"
            )
            .into_bytes(),
        ),
        Err(ReplayError::InvalidInput) => return None,
    };
    // The domain returns verified JSON object bytes; keep JS key order and string
    // escaping instead of round-tripping them through a second map or serializer.
    let mut output =
        format!("{{\"version\":{VERSION},\"mode\":\"replay\",\"receipt\":").into_bytes();
    if output.len().checked_add(receipt.len())?.checked_add(2)? > RESPONSE_CAP {
        return None;
    }
    output.extend_from_slice(&receipt);
    output.extend_from_slice(b"}\n");
    Some(output)
}

pub(super) fn response(control: Request) -> Option<Vec<u8>> {
    let Request {
        mode: Mode::Replay,
        metadata_bytes,
        payload_bytes,
        ..
    } = control;
    project(admitted_stream()?, metadata_bytes, payload_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const PAYLOAD: &[u8] = br#"{"ok":true}"#;
    const HASH: &str = "4062edaf750fb8074e7e83e0c9028c94e32468a8b6f1614774328ef045150f93";
    fn metadata() -> serde_json::Value {
        json!({
            "expectedSha256": HASH, "requestedId": "review_AAAAAAAAAAAAAAAAAAAAAAAA",
            "createdAt": "2026-12-07T00:00:00.000Z", "workspaceKey": "123456789abcdef0123456789abcdef0",
            "recordWorkspaceKey": "123456789abcdef0123456789abcdef0"
        })
    }
    fn body(meta: &serde_json::Value) -> (Vec<u8>, usize) {
        let mut b = serde_json::to_vec(meta).unwrap();
        let m = b.len();
        b.extend_from_slice(PAYLOAD);
        (b, m)
    }

    #[test]
    fn bounded_success_and_integrity_error_are_distinct() {
        let (b, m) = body(&metadata());
        let receipt: serde_json::Value =
            serde_json::from_slice(&project(&b[..], m, PAYLOAD.len()).unwrap()).unwrap();
        assert_eq!(receipt["version"], VERSION);
        assert_eq!(receipt["mode"], "replay");
        assert_eq!(receipt["receipt"]["ok"], true);
        assert_eq!(receipt["receipt"]["replayed"], true);
        let mut meta = metadata();
        meta["expectedSha256"] = json!("0".repeat(64));
        let (b, m) = body(&meta);
        let error: serde_json::Value =
            serde_json::from_slice(&project(&b[..], m, PAYLOAD.len()).unwrap()).unwrap();
        assert_eq!(
            error,
            json!({"version":VERSION,"mode":"replay","error":"integrityMismatch"})
        );
    }

    #[test]
    fn reject_scope_mismatch_unexpected_fields_and_inexact_framing() {
        let (b, m) = body(&metadata());
        for (n, w) in [
            (m, 0),
            (m, PAYLOAD.len() - 1),
            (m, PAYLOAD.len() + 1),
            (0, 1),
            (METADATA_CAP + 1, 1),
            (m, PAYLOAD_CAP + 1),
            (usize::MAX, usize::MAX),
        ] {
            assert!(project(&b[..], n, w).is_none());
        }
        let mut meta = metadata();
        meta["recordWorkspaceKey"] = json!("0".repeat(32));
        let (b, m) = body(&meta);
        assert!(project(&b[..], m, PAYLOAD.len()).is_none());
        let mut meta = metadata();
        meta["path"] = json!("unused");
        let (b, m) = body(&meta);
        assert!(project(&b[..], m, PAYLOAD.len()).is_none());
    }
}
