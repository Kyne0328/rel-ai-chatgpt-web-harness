//! Synthetic unit-source encodings to exercise the parser. Not custody
//! evidence for a genuine release artifact; actual stock replay is an
//! independent shell acceptance gate.

use super::*;

const ID: &str = "review_0123456789ABCDEFGHIJKLMNOPQRSTUV";
const KEY: &str = "0123456789abcdef0123456789abcdef";
const RAW_HASH: &str = "ed50ec685fdf5b02f9d731c272d4de2c0ecd55cfb951a376f05763818c9fd430";
const PAYLOAD_HASH: &str = "aa2e87607499faa1a5abf2a0071bdaf3b62a45395ca2aecdd37a19652d26fcc2";
const RAW: &str = r####"{
  "schemaVersion": 1,
  "checkpointId": "review_0123456789ABCDEFGHIJKLMNOPQRSTUV",
  "workspaceKey": "0123456789abcdef0123456789abcdef",
  "workspace": "fixture",
  "createdAt": "2026-11-22T14:07:00.004Z",
  "payloadSha256": "aa2e87607499faa1a5abf2a0071bdaf3b62a45395ca2aecdd37a19652d26fcc2",
  "payload": {
    "ok": true,
    "workspace": "fixture",
    "staged": false,
    "redactSensitive": false,
    "reviewScope": "workspace",
    "reviewedScope": "workspace",
    "reviewHash": "f2620e79f4ca1c3b7cbdbbf6e7cb96cbaef8f2d33756f83eef4419d8b71970e9",
    "reviewedFiles": [
      "note.txt"
    ],
    "excludedWorkspaceFilesComplete": true,
    "excludedWorkspaceFiles": [],
    "path": "note.txt",
    "status": "## main\n M note.txt\n",
    "branch": "main",
    "aheadBehind": null,
    "statusEntries": [
      {
        "path": "note.txt",
        "indexStatus": " ",
        "worktreeStatus": "M",
        "untracked": false,
        "raw": " M note.txt",
        "owner": "unknown"
      }
    ],
    "sessionChangedFiles": [],
    "baselineChangedFiles": [],
    "untrackedSessionFiles": [],
    "untrackedBaselineFiles": [],
    "diff": "diff --git a/note.txt b/note.txt\nindex abcdef0..abcdef1 100644\n--- a/note.txt\n+++ b/note.txt\n@@ -1 +1 @@\n-old\n+new  café \"quote\" \\ \t 🧭\n",
    "diffTruncated": false,
    "untrackedReadOmitted": false,
    "sensitiveReview": [],
    "sensitiveValuesReturned": false,
    "exitCode": 0
  }
}
"####;

fn hex(s: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap();
    }
    out
}

fn pin(raw: &str) -> ReviewReplayPin<'static> {
    ReviewReplayPin {
        checkpoint_id: ID,
        workspace_alias: "fixture",
        workspace_key: KEY,
        raw_sha256: Sha256::digest(raw.as_bytes()).into(),
        payload_sha256: hex(PAYLOAD_HASH),
    }
}

// Independent test-only whitespace compaction for mutations that are
// intentionally re-pinned. This is not the production parser or stock proof.
fn re_pin_payload(raw: &str) -> (String, ReviewReplayPin<'static>) {
    let (_, tail) = raw.split_once("\"payload\": ").unwrap();
    let payload = tail.strip_suffix("\n}\n").unwrap();
    let (mut in_string, mut escaped) = (false, false);
    let bytes: Vec<u8> = payload.bytes().filter(|&b| {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            true
        } else {
            if b == b'"' {
                in_string = true;
            }
            !b.is_ascii_whitespace()
        }
    }).collect();
    let hash = Sha256::digest(&bytes);
    let raw = raw.replace(PAYLOAD_HASH, &format!("{hash:x}"));
    let mut p = pin(&raw);
    p.payload_sha256 = hash.into();
    (raw, p)
}

#[test]
fn preserves_original_full_payload_and_only_replay_metadata() {
    let p = pin(RAW);
    assert_eq!(p.raw_sha256, hex(RAW_HASH));
    let result = verify_review_checkpoint(RAW.as_bytes(), &p).unwrap();
    let original: Value = serde_json::from_str(RAW).unwrap();
    assert_eq!(result["checkpointId"], ID);
    assert_eq!(result["createdAt"], "2026-11-22T14:07:00.004Z");
    assert_eq!(result["payloadSha256"], PAYLOAD_HASH);
    assert_eq!(result["replayed"], true);
    let mut projected = result.as_object().unwrap().clone();
    for key in ["checkpointId", "createdAt", "payloadSha256", "replayed"] {
        projected.remove(key);
    }
    assert_eq!(Value::Object(projected), original["payload"]);
    assert!(result["diff"].as_str().unwrap().contains("new  café \"quote\" \\ \t 🧭"));
    // Sorted map re-serialization does not preserve the stock producer's order,
    // regardless of serde_json's optional Map order backend.
    let sorted: std::collections::BTreeMap<_, _> =
        original["payload"].as_object().unwrap().iter().collect();
    let reordered = serde_json::to_vec(&sorted).unwrap();
    let sorted_hash: [u8; 32] = Sha256::digest(reordered).into();
    assert_ne!(sorted_hash, p.payload_sha256);
}

#[test]
fn independently_rejects_owner_pin_mismatches() {
    let mut p = pin(RAW);
    p.raw_sha256[1] ^= 1;
    assert!(verify_review_checkpoint(RAW.as_bytes(), &p).is_err());
    let mut p = pin(RAW);
    p.payload_sha256[2] ^= 1;
    assert!(verify_review_checkpoint(RAW.as_bytes(), &p).is_err());
    let mut p = pin(RAW);
    p.workspace_alias = "someone_else";
    assert!(verify_review_checkpoint(RAW.as_bytes(), &p).is_err());
    let mut p = pin(RAW);
    p.workspace_key = "1123456789abcdef0123456789abcdef";
    assert!(verify_review_checkpoint(RAW.as_bytes(), &p).is_err());
    let mut p = pin(RAW);
    p.checkpoint_id = "review_0123456789ABCDEFGHIJKLMNOPQRSTU0";
    assert!(verify_review_checkpoint(RAW.as_bytes(), &p).is_err());
    for id in ["/etc/passwd", "review_../", "review_short", " "] {
        p.checkpoint_id = id;
        assert!(verify_review_checkpoint(RAW.as_bytes(), &p).is_err());
    }
}

#[test]
fn rejects_nonstock_envelope_lexemes_nesting_and_ids_even_when_re_pinned() {
    let huge = " ".repeat(MAX_REVIEW_CHECKPOINT_BYTES + 1);
    assert!(verify_review_checkpoint(huge.as_bytes(), &pin(&huge)).is_err());
    let repeat_nesting = RAW.replace("\"aheadBehind\": null", &format!("\"aheadBehind\": {}null{}", "[".repeat(15), "]".repeat(15)));
    for raw in [
        RAW.trim_end().to_owned(),
        RAW.replace("  \"schemaVersion\": 1,", "  \"schemaVersion\": 1,\n  \"schemaVersion\": 1,"),
        RAW.replace("\"raw\": \" M note.txt\",", "\"raw\": \" M note.txt\",\n        \"raw\": \" M note.txt\","),
        RAW.replace("\"redactSensitive\": false,", "\"redactSensitive\": false,\n    \"redactSensitiv\\u0065\": false,"),
        RAW.replace("2026-11-22", "2026-02-30"),
        RAW.replace("schemaVersion\": 1", "schemaVersion\": 1.0"),
        RAW.replace("  \"schemaVersion\": 1,", " \"schemaVersion\": 1,"),
        RAW.replace("\"workspace\": \"fixture\",\n  \"createdAt\"", "\"workspace\": \"wrong\",\n  \"createdAt\""),
        RAW.replace(ID, "review_id_not_from_writer"),
        RAW.replace("note.txt", "note\\/txt"),
        repeat_nesting,
    ] {
        let (raw, p) = if raw.ends_with("\n}\n") { re_pin_payload(&raw) } else { (raw.clone(), pin(&raw)) };
        assert!(verify_review_checkpoint(raw.as_bytes(), &p).is_err());
    }
}

#[test]
fn independently_rejects_unsupported_payloads_that_have_matching_digests() {
    for raw in [
        RAW.replace("\"ok\": true", "\"ok\": false"),
        RAW.replace("\"redactSensitive\": false", "\"redactSensitive\": true"),
        RAW.replace("\"diffTruncated\": false", "\"diffTruncated\": true"),
        RAW.replace("\"untrackedReadOmitted\": false", "\"untrackedReadOmitted\": true"),
        RAW.replace("\"reviewScope\": \"workspace\"", "\"reviewScope\": \"task\""),
        RAW.replace("\"path\": \"note.txt\"", "\"path\": \"../note.txt\""),
        RAW.replace(" M note.txt", "?? note.txt"),
        RAW.replace("\"owner\": \"unknown\"", "\"owner\": \"session\""),
        RAW.replace("\"sensitiveReview\": []", "\"sensitiveReview\": [\n      true\n    ]"),
        RAW.replace("\"exitCode\": 0", "\"checkpointId\": \"forged\",\n    \"exitCode\": 0"),
        RAW.replace("\"exitCode\": 0", "\"exitCode\": 1"),
        RAW.replace("-old\\n+", "-old\\n+authorization: bearer example "),
        RAW.replace("-old\\n+", "-old\\ndiff --git a/other.txt b/other.txt\\n+"),
    ] {
        let (raw, p) = re_pin_payload(&raw);
        assert!(verify_review_checkpoint(raw.as_bytes(), &p).is_err());
    }
}

#[test]
fn staged_mode_preserves_original_review_status() {
    let changed = RAW
        .replace("\"staged\": false", "\"staged\": true")
        .replace("\"indexStatus\": \" \"", "\"indexStatus\": \"M\"")
        .replace("\"worktreeStatus\": \"M\"", "\"worktreeStatus\": \" \"")
        .replace(" M note.txt", "M  note.txt");
    let (raw, p) = re_pin_payload(&changed);
    let result = verify_review_checkpoint(raw.as_bytes(), &p).unwrap();
    assert_eq!(result["staged"], true);
    assert_eq!(result["status"], "## main\nM  note.txt\n");
    assert_eq!(result["statusEntries"][0]["raw"], "M  note.txt");
}

#[test]
fn reads_the_exact_tagged_stock_checkpoint_without_changing_the_diff_bytes() {
    // Exact private synthetic v1.3.0 oracle bytes; no real user data.
    let raw = r#####"{
  "schemaVersion": 1,
  "checkpointId": "review_ivh67NcMnQVLV3HIDmpVWgIG-9sTKc1o",
  "workspaceKey": "901822797e5ecc90bda5c2374605b16d",
  "workspace": "demo",
  "createdAt": "2026-12-05T08:26:45.368Z",
  "payloadSha256": "39ed4ed9df90074eb3be51882da83fe2d55ab6a2ae461d5a6c1975d61c01e3ad",
  "payload": {
    "ok": true,
    "workspace": "demo",
    "staged": false,
    "redactSensitive": false,
    "reviewScope": "workspace",
    "reviewedScope": "workspace",
    "reviewHash": "57bec0745686e5b175f0df214f18ee07fd0fcc2ccb808f4c64d99bbfe300d3ce",
    "reviewedFiles": [
      "checklist.txt"
    ],
    "excludedWorkspaceFilesComplete": true,
    "excludedWorkspaceFiles": [],
    "path": "checklist.txt",
    "status": "## main\n M checklist.txt\n",
    "branch": "main",
    "aheadBehind": null,
    "statusEntries": [
      {
        "path": "checklist.txt",
        "indexStatus": " ",
        "worktreeStatus": "M",
        "untracked": false,
        "raw": " M checklist.txt",
        "owner": "unknown"
      }
    ],
    "sessionChangedFiles": [],
    "baselineChangedFiles": [],
    "untrackedSessionFiles": [],
    "untrackedBaselineFiles": [],
    "diff": "diff --git a/checklist.txt b/checklist.txt\nindex 58516f1..8c2655f 100644\n--- a/checklist.txt\n+++ b/checklist.txt\n@@ -1,5 +1,5 @@\n Review checklist\n-review-state = pending\n+review-state = reviewed\n Shared marker\n Shared marker\n Keep this café line.",
    "diffTruncated": false,
    "untrackedReadOmitted": false,
    "sensitiveReview": [],
    "sensitiveValuesReturned": false,
    "exitCode": 0
  }
}
"#####.as_bytes();
    let original: Value = serde_json::from_slice(raw).unwrap();
    let pin = ReviewReplayPin {
        checkpoint_id: original["checkpointId"].as_str().unwrap(),
        workspace_alias: "demo",
        workspace_key: original["workspaceKey"].as_str().unwrap(),
        raw_sha256: hex("e7d82979b7af65f8274d2a9093b168a8f071fe92af48efe6d9023359b7feb1bb"),
        payload_sha256: hex("39ed4ed9df90074eb3be51882da83fe2d55ab6a2ae461d5a6c1975d61c01e3ad"),
    };
    let original_diff = original["payload"]["diff"].as_str().unwrap();
    assert!(!original_diff.ends_with('\n'));
    let approved = verify_review_checkpoint(raw, &pin).unwrap();
    assert_eq!(approved["diff"], original_diff);
    assert!(!approved["diff"].as_str().unwrap().ends_with('\n'));
    assert_eq!(approved["reviewHash"], original["payload"]["reviewHash"]);
    assert!(check_text_diff(&original_diff.replace("+review-state", "review-state"), "checklist.txt").is_err());
    assert!(check_text_diff(&original_diff.replace("@@ -1,5 +1,5 @@", "@@ -1,5 +1,6 @@"), "checklist.txt").is_err());
}
