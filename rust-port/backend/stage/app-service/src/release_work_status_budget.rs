//! Scoped subset of 1.3.0 control response budgets. Neither authorization,
//! released runtime metadata, background operations nor spills belong here.
use super::{Fault, Result};
use serde_json::Value;
#[cfg(any(target_os = "linux", test))]
use serde_json::json;

pub(crate) fn status_budget_field(args: &Value) -> Result<Option<usize>> {
    args.get("maxResponseBytes")
        .map(|v| {
            v.as_f64()
                .filter(|n| n.fract() == 0.0 && (2048.0..=524_288.0).contains(n))
                .map(|n| n as usize)
                .ok_or(Fault::InvalidInput)
        })
        .transpose()
}

pub(super) fn explicitly_closed(task: &Value) -> bool {
    matches!(
        (
            task["status"].as_str(),
            task["endReason"].as_str(),
            task["completionKnown"].as_bool()
        ),
        (Some("completed"), Some("explicit_completion"), Some(true))
            | (
                Some("cancelled"),
                Some("explicit_cancellation"),
                Some(false)
            )
    )
}

/// A byte cap can bound the same already-authorized awaiting-plan receipt
/// without granting access to runtime activity or historical status.
pub(super) fn eligible(task: &Value) -> bool {
    explicitly_closed(task)
        || (task["status"] == "planning"
            && task["state"] == "waiting"
            && task["completionKnown"] == false
            && task["validation"] == "not_run"
            && ["endReason", "terminalReason", "endedAt", "completedAt", "cancelledAt"]
                .into_iter()
                .all(|key| task[key].is_null()))
}

#[cfg(any(target_os = "linux", test))]
fn len(v: &Value) -> usize {
    serde_json::to_vec(v)
        .expect("JSON Value serialization")
        .len()
}

/// No body or receipt is withheld silently: match release's minimal fallback
/// core, and report scoped payload size rather than implying omitted runtime
/// metadata or operation history was present.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn returned_status_budget(result: &mut Value, limit: usize) {
    let payload = &result["structuredContent"];
    let bytes = len(payload);
    if bytes > limit - 1024 {
        result["structuredContent"] = json!({
            "ok":payload["ok"],"work_id":payload["work_id"],"truncated":true,"originalBytes":bytes
        });
    }
    let complete = result["structuredContent"]["truncated"] != true;
    result["structuredContent"]["responseBudget"] = json!({
        "maxResponseBytes":limit,"returnedBytes":0,"complete":complete
    });
    // Like the release, stabilize the self-counting byte receipt over three
    // passes. Measures the exact result object, including this service's
    // transport metadata but excluding JSON-RPC framing and ID.
    for _ in 0..3 {
        let returned = len(result);
        result["structuredContent"]["responseBudget"]["returnedBytes"] = json!(returned);
    }
    debug_assert!(len(result) <= limit);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn budget_measures_serialized_utf8_and_keeps_only_identity_on_overflow() {
        for n in [3, 251, 800] {
            let payload =
                json!({"ok":true,"work_id":"test-owned","task":{"summary":"é\n".repeat(n)}});
            let mut result = json!({"structuredContent":payload,"content":[{"type":"text","text":"value"}],"isError":false});
            let bytes = len(&payload);
            returned_status_budget(&mut result, 2048);
            let r = &result["structuredContent"];
            assert_eq!(r["responseBudget"]["returnedBytes"], len(&result));
            assert_eq!(r["responseBudget"]["complete"], bytes <= 1024);
            if bytes > 1024 {
                assert_eq!(r["originalBytes"], bytes);
                assert_eq!(r["work_id"], "test-owned");
                assert!(r.get("task").is_none());
            } else {
                assert_eq!(r["task"], payload["task"]);
            }
        }
    }
    #[test]
    fn only_known_waiting_phase_can_use_open_budget() {
        let open = json!({"status":"planning","state":"waiting",
            "completionKnown":false,"validation":"not_run"});
        assert!(eligible(&open));
        for (key, value) in [
            ("status", json!("running")),
            ("state", json!("working")),
            ("completionKnown", json!(true)),
            ("validation", json!("passed")),
            ("endedAt", json!("2026-12-04T00:00:00.000Z")),
            ("completedAt", json!(42)),
            ("cancelledAt", json!("")),
            ("endReason", json!("unknown")),
            ("terminalReason", json!("unknown")),
        ] {
            let mut row = open.clone();
            row[key] = value;
            assert!(!eligible(&row));
        }
    }
    #[test]
    fn only_original_terminal_provenance_can_use_budget() {
        assert!(explicitly_closed(
            &json!({"status":"completed","endReason":"explicit_completion","completionKnown":true})
        ));
        assert!(explicitly_closed(
            &json!({"status":"cancelled","endReason":"explicit_cancellation","completionKnown":false})
        ));
        for v in [
            json!({"status":"completed","completionKnown":true}),
            json!({"status":"planning","endReason":"explicit_completion","completionKnown":true}),
            json!({"status":"cancelled","endReason":"explicit_cancellation","completionKnown":true}),
        ] {
            assert!(!explicitly_closed(&v));
        }
        for v in [
            json!("2048"),
            json!(2047),
            json!(2048.25),
            json!(524289),
            Value::Null,
        ] {
            assert_eq!(
                status_budget_field(&json!({"maxResponseBytes":v})),
                Err(Fault::InvalidInput)
            );
        }
    }
}
