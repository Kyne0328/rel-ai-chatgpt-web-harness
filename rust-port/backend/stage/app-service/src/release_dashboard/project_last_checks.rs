//! Passive recorded Last checks label for the existing selected Projects detail.
//! No probe, execution, validation refresh, policy decision, alias or path data.
use serde_json::{Value, json};

pub const FIELD: &str = "projectLastChecksPresentation";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RecordedResult {
    Passed,
    Failed,
}

impl RecordedResult {
    fn from_existing_record(status: &Value) -> Option<Self> {
        match status.as_str()? {
            "passed" => Some(Self::Passed),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }

    fn released_label(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
        }
    }
}

/// Call only on an already projected lastValidation object selected from the
/// configured alias's successful owner-approved closed history read. Never
/// use this on draft path-preflight, live validation or missing history.
pub fn attach_to_closed_last_validation(last: &mut Value) {
    let Some(record) = last.as_object_mut() else {
        return;
    };
    record.remove(FIELD);
    let Some(result) = record
        .get("status")
        .and_then(RecordedResult::from_existing_record)
    else {
        return;
    };
    // Timestamps, provenance, details, permissions and actions are not
    // migrated here. The original relative-clock path consumes completedAt.
    record.insert(
        FIELD.into(),
        json!({"schemaVersion":1,"label":result.released_label()}),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_recorded_labels_no_retained_extension() {
        for (raw, accepted) in [
            (json!("passed"), true),
            (json!("failed"), true),
            (json!("stale"), false),
            (json!("not_run"), false),
            (json!("PASSED"), false),
            (json!("unknown"), false),
            (json!(true), false),
            (Value::Null, false),
        ] {
            let mut input = json!({"status":raw,"completedAt":null,FIELD:{"raw":"untrusted"}});
            attach_to_closed_last_validation(&mut input);
            if accepted {
                assert_eq!(input[FIELD]["label"], raw);
                assert_eq!(input[FIELD]["schemaVersion"], 1);
                assert_eq!(input[FIELD].as_object().unwrap().len(), 2);
            } else {
                assert!(input.get(FIELD).is_none());
            }
            assert_eq!(input["status"], raw);
            assert_eq!(input["completedAt"], Value::Null);
        }
        let mut absent = Value::Null;
        attach_to_closed_last_validation(&mut absent);
        assert!(absent.is_null());
    }
}
