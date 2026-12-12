use relai_review_replay::{
    MAX_CREATED_AT_BYTES, MAX_PAYLOAD_BYTES, MAX_RECEIPT_BYTES, ReplayError, verify_and_project,
};
use sha2::{Digest, Sha256};

const ID: &str = "review_abcdefghijklmnopqrstuvwx";
const DATE: &str = "2026-12-07T08:00:00.000Z";
// Exact JSON.stringify outputs and digests independently computed with Node's crypto.
const TASK: &str = r#"{"ok":true,"workspace":"saved-alias","reviewScope":"task","work_id":"w-1","reviewedFiles":["app.js"],"mixedOwnershipPaths":["app.js","excluded.txt"],"scopeUncertain":true,"validationMutationEvidence":{"detail":"keep here, not in connector output"},"diff":"@@\n+v\n"}"#;
const TASK_SHA: &str = "92138bd8730881978331ad5be098d39efdb7c57893e540f58d867abd577ed96b";
const PARTIAL: &str = r#"{"ok":true,"workspace":"saved","reviewedScope":"workspace","diffTruncated":true,"untrackedReadOmitted":true,"untrackedSessionFiles":["new.txt"],"diff":"preview only\n"}"#;
const PARTIAL_SHA: &str = "d7b00cd610526a1a1282df9b9c13b54b904a8ee328c5fa578f383ac393e8727b";

fn stored_sha(payload: &[u8]) -> String {
    format!("{:x}", Sha256::digest(payload))
}

#[test]
fn task_and_partial_receipts_preserve_saved_aliases_and_absence_of_fields() {
    for (payload, sha) in [(TASK, TASK_SHA), (PARTIAL, PARTIAL_SHA)] {
        let expected = format!(
            r#"{},"checkpointId":"{ID}","payloadSha256":"{sha}","createdAt":"{DATE}","replayed":true}}"#,
            payload.strip_suffix('}').unwrap()
        );
        assert_eq!(
            verify_and_project(payload.as_bytes(), sha, ID, DATE).unwrap(),
            expected.as_bytes()
        );
    }
}

#[test]
fn js_spread_overwrites_in_place_and_preserves_raw_nested_lexemes() {
    let payload = br#"{"2":"y","10":"x","replayed":false,"z":1e+21,"createdAt":"old","checkpointId":null,"meta":{"surrogate":"\ud800"},"payloadSha256":"old"}"#;
    let sha = "a4cb00ce0b2349fc125f7715d24b8394dd74772e4464bf0fd5808505221ecc23";
    let expected = format!(
        r#"{{"2":"y","10":"x","replayed":true,"z":1e+21,"createdAt":"{DATE}","checkpointId":"{ID}","meta":{{"surrogate":"\ud800"}},"payloadSha256":"{sha}"}}"#
    );
    assert_eq!(
        verify_and_project(payload, sha, ID, DATE).unwrap(),
        expected.as_bytes()
    );
}

#[test]
fn integrity_uses_exact_complete_bytes_not_map_or_plaintext() {
    for changed in [
        TASK.replace("saved-alias", "other-alias"),
        TASK.replace(
            r#""ok":true,"workspace":"saved-alias""#,
            r#""workspace":"saved-alias","ok":true"#,
        ),
    ] {
        assert_eq!(
            verify_and_project(changed.as_bytes(), TASK_SHA, ID, DATE),
            Err(ReplayError::IntegrityMismatch)
        );
    }
}

#[test]
fn invalid_inputs_never_produce_partial_receipts() {
    for invalid in [
        &b"[]"[..],
        b"null",
        b"42",
        b"{}{}",
        br#"{"a":1,"a":2}"#,
        br#"{"\u0063heckpointId":"shadow"}"#,
        br#"{"diff":"unterminated}"#,
        &[b'{', b'"', b'x', b'"', b':', b'"', 0xff, b'"', b'}'],
    ] {
        assert_eq!(
            verify_and_project(invalid, &stored_sha(invalid), ID, DATE),
            Err(ReplayError::InvalidInput)
        );
    }
    for invalid_id in [
        "review_short",
        "../review_abcdefghijklmnopqrstuvwx",
        " review_abcdefghijklmnopqrstuvwx",
        &format!("review_{}", "a".repeat(161)),
    ] {
        assert_eq!(
            verify_and_project(TASK.as_bytes(), TASK_SHA, invalid_id, DATE),
            Err(ReplayError::InvalidInput)
        );
    }
    for invalid_sha in ["not-hex", &TASK_SHA.to_uppercase()] {
        assert_eq!(
            verify_and_project(TASK.as_bytes(), invalid_sha, ID, DATE),
            Err(ReplayError::InvalidInput)
        );
    }
}

#[test]
fn bound_applies_before_hashing_and_includes_all_projected_metadata() {
    let mut data = br#"{"diff":""#.to_vec();
    data.resize(MAX_PAYLOAD_BYTES - 2, b'x');
    data.extend_from_slice(br#""}"#);
    let max_id = format!("review_{}", "a".repeat(160));
    let date = "\0".repeat(MAX_CREATED_AT_BYTES);
    let receipt = verify_and_project(&data, &stored_sha(&data), &max_id, &date).unwrap();
    assert!(receipt.len() <= MAX_RECEIPT_BYTES);
    let value: serde_json::Value = serde_json::from_slice(&receipt).unwrap();
    assert_eq!(value["createdAt"], date);
    data.push(b' ');
    assert_eq!(
        verify_and_project(&data, TASK_SHA, ID, DATE),
        Err(ReplayError::InvalidInput)
    );
    assert_eq!(
        verify_and_project(
            TASK.as_bytes(),
            TASK_SHA,
            ID,
            &"x".repeat(MAX_CREATED_AT_BYTES + 1)
        ),
        Err(ReplayError::InvalidInput)
    );
}

const KEY: &str = "aaabbbcccdddeeefff12345678ed4930";

fn saved_record(payload: &str, digest: &str) -> String {
    format!(
        r#"{{
            "schemaVersion": 1,
            "checkpointId": "{ID}",
            "workspaceKey": "{KEY}",
            "workspace": "old-alias",
            "createdAt": "{DATE}",
            "payloadSha256": "{digest}",
            "payload": {payload}
        }}"#
    )
}

#[test]
fn installed_replay_uses_the_physical_workspace_and_exact_issuer_bytes() {
    use relai_review_replay::{RecordError, project_saved_record};
    let compact =
        r#"{"ok":true,"workspace":"old-alias","diff":"     \"x  y\"  \\ \n \ud800","n":1e+21}"#;
    let pretty = r#"{
        "ok": true,
        "workspace": "old-alias",
        "diff": "     \"x  y\"  \\ \n \ud800",
        "n": 1e+21
    }"#;
    let sha = stored_sha(compact.as_bytes());
    let record = saved_record(pretty, &sha);
    let projected = project_saved_record(record.as_bytes(), KEY, ID).unwrap();
    assert_eq!(
        projected.as_bytes(),
        verify_and_project(compact.as_bytes(), &sha, ID, DATE).unwrap()
    );
    assert_eq!(
        project_saved_record(record.as_bytes(), "00000000000000000000000000000000", ID),
        Err(RecordError::WrongWorkspace)
    );
    let changed = record.replace("x  y", "x a ");
    assert_eq!(
        project_saved_record(changed.as_bytes(), KEY, ID),
        Err(RecordError::IntegrityMismatch)
    );
    assert_eq!(
        project_saved_record(record.as_bytes(), KEY, "../elsewhere"),
        Err(RecordError::Invalid)
    );
    assert_eq!(
        project_saved_record(saved_record("null", &sha).as_bytes(), KEY, ID),
        Err(RecordError::Invalid)
    );
}

#[test]
fn full_issuer_review_and_legacy_array_never_fall_back_to_the_finite_helper() {
    use relai_review_replay::project_saved_record;
    let data = "x".repeat(5 * 1024 * 1024);
    let payload = format!(r#"{{"ok":true,"diff":"{data}"}}"#);
    let digest = stored_sha(payload.as_bytes());
    let record = saved_record(&payload, &digest);
    assert!(verify_and_project(payload.as_bytes(), &digest, ID, DATE).is_err());
    let receipt = project_saved_record(record.as_bytes(), KEY, ID).unwrap();
    assert!(receipt.contains(&data) && receipt.ends_with(r#""replayed":true}"#));
    let array = r#"["one",{"a":1}]"#;
    let digest = stored_sha(array.as_bytes());
    let record = saved_record(array, &digest);
    assert!(verify_and_project(array.as_bytes(), &digest, ID, DATE).is_err());
    let receipt = project_saved_record(record.as_bytes(), KEY, ID).unwrap();
    assert!(receipt.starts_with(r#"{"0":"one","1":{"a":1},"checkpointId":"#));
}
