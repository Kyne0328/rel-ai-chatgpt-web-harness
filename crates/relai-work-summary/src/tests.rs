use super::*;
use serde_json::{Value, json};

fn compact(input: Value) -> Value {
    serde_json::to_value(compact_session_json(&serde_json::to_vec(&input).unwrap()).unwrap())
        .unwrap()
}

#[test]
fn durable_session_summary_matches_stock_normal_shape() {
    assert_eq!(
        compact(json!({
            "title":"Fix connector timeout", "objective":"Fix connector timeout without changing unrelated behavior.",
            "status":"waiting", "changedFiles":["src/connector.js"], "validationStatus":"passed",
            "summary":"Kept the connector alive after idle recovery.",
            "currentStage":"Verification", "currentActivity":"Ran focused connector tests.", "lastTool":"relai_validate", "lastOutcome":"succeeded",
            "plan":{"revision":4,"steps":[{"id":"inspect","title":"Inspect connector","status":"completed"},{"id":"verify","title":"Verify recovery","status":"in_progress","detail":"Run focused connector tests."}]},
            "workflowEvidence":[{"kind":"check","outcome":"passed","sourceTool":"relai_validate","commandId":"test:connector","paths":["src/connector.js"]}],"events":[{}]
        })),
        json!({
            "goal":"Fix connector timeout without changing unrelated behavior.","status":"waiting","changes":["src/connector.js"],"validation":"passed",
            "summary":"Kept the connector alive after idle recovery.","current":{"stage":"Verification","activity":"Ran focused connector tests.","tool":"relai_validate","outcome":"succeeded"},
            "plan":{"revision":4,"steps":[{"id":"inspect","title":"Inspect connector","status":"completed"},{"id":"verify","title":"Verify recovery","status":"in_progress","detail":"Run focused connector tests."}]},
            "recentEvidence":[{"kind":"check","outcome":"passed","tool":"relai_validate","check":"test:connector","paths":["src/connector.js"]}]
        })
    );
}
#[test]
fn whitespace_choice_numbering_and_omission() {
    assert_eq!(compact(json!({})), json!({}));
    assert_eq!(
        compact(json!({
            "objective":" ","title":"ignored","resultSummary":"", "summary":"\u{feff}kept\u{feff}",
            "currentActivity":" ", "operation":"ignored","validationStatus":" ", "validation":"ignored","contextSummary":"\u{85}hello\u{85}",
            "changedFiles":[""," a ","a","A","a"],"plan":{"revision":-2,"steps":[{},{"title":"two"},{"id":" ","title":"  three ","status":" "}]}
        })),
        json!({"summary":"kept","hostContextSummary":"\u{85}hello\u{85}","changes":["a","A"],"plan":{"revision":0,
        "steps":[{"id":"step-2","title":"two","status":"pending"},{"id":"","title":"three","status":""}]}})
    );
}
#[test]
fn recovery_activity_wins_and_filters_before_last_three() {
    assert_eq!(
        compact(
            json!({"events":[{"status":"old"},{"category":"ignored"},{"message":" one "},{"internalOperation":" work.begin ","tool":"ignore"},
        {"summary":" ","message":"not used","status":" finished "},{"status":" running ","tool":"ignore"},
        {"internalOperation":"work.status","summary":"ignore"},{"category":" ","workspaceRelativePath":" a ","changedFiles":["a","b"," c","d","e","f"]},{}],
        "workflowEvidence":[{"commandId":"ignore"}]})
        ),
        json!({"recentEvidence":[{"kind":"activity","summary":"one"},
            {"kind":"activity","outcome":"finished"},{"kind":"activity","paths":["a","b","c","d","e"]}]})
    );
}
#[test]
fn empty_fallback_evidence_does_not_extend_search_window() {
    assert_eq!(
        compact(
            json!({"events":[{"status":"running"}],"workflowEvidence":[{"kind":"past"},{"outcome":"ok"},{"sourceTool":"   "},{"commandId":"now"}]})
        ),
        json!({"recentEvidence":[{"outcome":"ok"},{"check":"now"}]})
    );
}
#[test]
fn rejects_unselected_fields_types_duplicates_positional_structs_and_authority() {
    for raw in [
        r#"{"events":[{"metadata":{}}]}"#,
        r#"{"events":[{"stdout":"secret"}]}"#,
        r#"{"workflowEvidence":[{"command":"secret"}]}"#,
        r#"{"continuity":{}}"#,
        r#"{"title":"a","title":"b"}"#,
        r#"{"plan":{"steps":[{"status":"a","status":"b"}]}}"#,
        r#"{"title":null}"#,
        r#"{"plan":null}"#,
        r#"{"plan":{"revision":9007199254740992,"steps":[]}}"#,
        r#"{"plan":{"revision":1.5,"steps":[]}}"#,
        r#"{"plan":{}}"#,
        r#"{"title":"\ud800"}"#,
        r#"[]"#,
        r#"{"events":[[]]}"#,
        r#"{"workflowEvidence":[null]}"#,
        r#"{"plan":{"steps":[[]]}}"#,
        r#"{"plan":[0,[]]}"#,
    ] {
        assert!(compact_session_json(raw.as_bytes()).is_none(), "{raw}");
    }
}
#[test]
fn bounds_are_inclusive_and_never_truncate_a_record_into_scope() {
    let empty = " ".repeat(MAX_INPUT_BYTES - 2) + "{}";
    assert!(compact_session_json(empty.as_bytes()).is_some());
    assert!(compact_session_json((empty + " ").as_bytes()).is_none());
    let path_count = |n| {
        serde_json::to_vec(&json!({"events":[{"status":"running","changedFiles":vec!["";n]}]}))
            .unwrap()
    };
    assert!(compact_session_json(&path_count(256)).is_some());
    assert!(compact_session_json(&path_count(257)).is_none());
}
