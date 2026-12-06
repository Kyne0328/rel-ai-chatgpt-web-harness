//! Existing “Needs attention” copy for two explicit sealed selected-session
//! outcomes only. No command, mutable control, record/path/text or inference.
use serde_json::{Value, json};

pub const FIELD: &str = "retainedValidationNotice";
const STALE: &str =
    "Validation is out of date. Recheck the current files before relying on this result.";
const FAILED: &str = "Checks failed";

/// Invoke only on an authenticated successful closed-history selected detail
/// from the exact matched graph. Not V10, live/Goal replies or activity-only.
/// Do not serialize action authority, identity, dates, arguments or outputs.
pub fn attach_closed_selected_notice(session: &mut Value) {
    let Some(record) = session.as_object_mut() else {
        return;
    };
    record.remove(FIELD);
    if record.get("activeCalls").and_then(Value::as_f64) != Some(0.0)
        || !record
            .get("currentOperations")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
    {
        return;
    }
    let status = record.get("status").and_then(Value::as_str);
    let validation = record.get("validation").and_then(Value::as_str);
    let (label, message) = match (status, validation) {
        (Some("completed"), Some("stale")) => ("stale", STALE),
        (Some("failed"), Some("failed")) => ("failed", FAILED),
        _ => return,
    };
    record.insert(
        FIELD.into(),
        json!({"schemaVersion":1,"kind":label,"message":message}),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_only_allowed_message_and_ignores_live_or_unknown() {
        for (status, validation, calls, operations, expected) in [
            ("completed", "stale", 0, json!([]), Some(STALE)),
            ("failed", "failed", 0, json!([]), Some(FAILED)),
            ("failed", "stale", 0, json!([]), None),
            ("completed", "passed", 0, json!([]), None),
            ("cancelled", "failed", 0, json!([]), None),
            ("running", "failed", 0, json!([]), None),
            ("failed", "failed", 1, json!([]), None),
            ("failed", "failed", 0, json!([{}]), None),
            ("failed", "failed", 0, Value::Null, None),
        ] {
            let mut row = json!({"status":status,"validation":validation,"activeCalls":calls,
                "currentOperations":operations,FIELD:{"raw":"do not trust persisted extension"}});
            attach_closed_selected_notice(&mut row);
            assert_eq!(row[FIELD]["message"].as_str(), expected);
            assert_eq!(row.get(FIELD).is_some(), expected.is_some());
        }
    }
}
