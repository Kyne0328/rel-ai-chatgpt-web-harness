//! Presentation of exact previously authorized, closed Dashboard history rows.
//! No selection, status inference, file/network IO, path, action or identity output.
use serde_json::{Value, json};

pub const FIELD: &str = "homeLatestTaskPresentation";
const MAX_SAFE_INTEGER: u64 = (1u64 << 53) - 1;
const MAX_COUNT: u32 = 1_000_000;

fn positive_count(value: &Value) -> Option<u32> {
    // DashboardHistory serializes counts as JSON numbers backed by f64.
    // A zero may have been backfilled for a missing source fact; keep the exact
    // existing React presentation for it rather than certifying recorded zero.
    let value = value.as_f64()?;
    (value >= 1.0 && value <= f64::from(MAX_COUNT) && value.fract() == 0.0).then_some(value as u32)
}

fn project(task: &Value) -> Option<Value> {
    let stamp = task["historyUpdatedAtMs"].as_u64()?;
    if stamp == 0
        || stamp > MAX_SAFE_INTEGER
        || task["state"] != "ended"
        || task["activeCalls"].as_f64() != Some(0.0)
    {
        return None;
    }
    let value = task["status"].as_str()?;
    if !match value {
        "completed" => task["completionKnown"] == true,
        "failed" | "cancelled" => task["completionKnown"] == false,
        _ => false,
    } {
        return None;
    }
    let actions_text =
        positive_count(&task["toolCallCount"]).map(|count| format!("{count} actions"));
    let warning_text = (value == "completed")
        .then(|| positive_count(&task["failedToolCallCount"]))
        .flatten()
        .map(|count| format!(" · {count} warning{}", if count == 1 { "" } else { "s" }));
    Some(json!({
        "schemaVersion":1, "historyUpdatedAtMs":stamp, "value":value,
        "actionsText":actions_text, "warningText":warning_text
    }))
}

/// Call only on the direct successful row result of the owner's closed
/// DashboardHistory read, while serializing the already authenticated V10
/// snapshot for the matching frontend. Never call on live or generic input.
///
/// Always strip a pre-existing reserved field (never treat persisted strings as
/// authority), whether or not this row can receive the confirmed projection.
pub fn attach_from_closed_history(rows: &mut [Value]) {
    for row in rows {
        if let Some(object) = row.as_object_mut() {
            object.remove(FIELD);
        }
        if let Some(presentation) = project(row) {
            row[FIELD] = presentation;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn completed(actions: Value, warnings: Value) -> Value {
        json!({"state":"ended","status":"completed","completionKnown":true,"activeCalls":0,
            "historyUpdatedAtMs":17,"toolCallCount":actions,"failedToolCallCount":warnings})
    }

    #[test]
    fn exact_count_grammar_and_no_zero_inference() {
        let cases = [
            (
                completed(json!(1.0), json!(1.0)),
                json!("1 actions"),
                json!(" · 1 warning"),
            ),
            (
                completed(json!(7), json!(2)),
                json!("7 actions"),
                json!(" · 2 warnings"),
            ),
            (completed(json!(0), json!(0)), Value::Null, Value::Null),
            (completed(json!("5"), json!(1.2)), Value::Null, Value::Null),
            (
                completed(json!(1_000_001), json!(-1)),
                Value::Null,
                Value::Null,
            ),
        ];
        for (row, actions, warnings) in cases {
            let result = project(&row).unwrap();
            assert_eq!(result["actionsText"], actions);
            assert_eq!(result["warningText"], warnings);
        }
    }

    #[test]
    fn requires_closed_terminal_witness_and_replaces_untrusted_copy() {
        let mut rows = vec![
            completed(json!(2), json!(1)),
            completed(json!(2), json!(1)),
            completed(json!(2), json!(1)),
            completed(json!(2), json!(1)),
            completed(json!(2), json!(1)),
        ];
        for row in &mut rows {
            row[FIELD] = json!({"untrusted":"discard"});
        }
        rows[1]["status"] = json!("running");
        rows[2]["state"] = json!("working");
        rows[3]["completionKnown"] = Value::Null;
        rows[4]["historyUpdatedAtMs"] = json!(0);
        attach_from_closed_history(&mut rows);
        assert_eq!(rows[0][FIELD]["value"], "completed");
        assert!(rows[0][FIELD].get("untrusted").is_none());
        assert!(rows[1..].iter().all(|row| row.get(FIELD).is_none()));
    }
}
