//! Saved Task Plan presentation, not a Work action or writer. The caller is
//! the existing admitted closed-history display, not the attached Work codec.
use serde_json::{Map, Value, json};

const MAX_STEPS: usize = 50;
const MAX_REVISION: u64 = 9_007_199_254_740_991;
const MAX_INPUT_TEXT_UTF16: usize = 100_000;
const TERMINAL_NOTE: &str = "Task completed before this step reported a terminal outcome.";

fn display(value: &Value, cap: usize) -> String {
    let scalar;
    let text = match value {
        Value::String(text) => text.as_str(),
        Value::Number(_) | Value::Bool(_) => {
            scalar = value.to_string();
            &scalar
        }
        // Unknown nested structures are not presentation text.
        _ => "",
    };
    let mut count = 0;
    let prefix = text
        .char_indices()
        .find_map(|(offset, ch)| {
            count += ch.len_utf16();
            (count > MAX_INPUT_TEXT_UTF16).then_some(offset)
        })
        .unwrap_or(text.len());
    super::sanitize(&text[..prefix], cap)
}

fn revision(value: &Value) -> Option<u64> {
    // The tagged plan writer uses numeric revisions. Preserve common legacy
    // scalar coercions for read display but never wrap beyond a safe integer.
    let n = match value {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse::<f64>().unwrap_or(0.0),
        Value::Bool(true) => 1.0,
        _ => 0.0,
    };
    if !n.is_finite() || n > MAX_REVISION as f64 {
        return None;
    }
    Some(n.floor().max(0.0) as u64)
}

fn status(value: &Value) -> &'static str {
    match value
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "completed" => "completed",
        "skipped" => "skipped",
        "in_progress" => "in_progress",
        "blocked" => "blocked",
        _ => "pending",
    }
}

fn project(raw: Value, completed: bool) -> Option<Value> {
    if raw.is_null() {
        return Some(raw);
    }
    let plan = raw.as_object()?;
    let mut rev = revision(plan.get("revision").unwrap_or(&Value::Null))?;
    let mut changed = false;
    let mut steps = Vec::new();
    if let Some(source) = plan.get("steps").and_then(Value::as_array) {
        for (index, source) in source.iter().take(MAX_STEPS).enumerate() {
            if !source.is_object() {
                continue;
            }
            let title = display(&source["title"], 300);
            if title.is_empty() {
                continue;
            }
            let id = display(&source["id"], 80);
            let id = if id.is_empty() {
                format!("step-{}", index + 1)
            } else {
                id
            };
            let mut current = status(&source["status"]);
            let mut detail = display(&source["detail"], 500);
            if completed && !matches!(current, "completed" | "skipped") {
                current = "skipped";
                changed = true;
                detail = if detail.is_empty() {
                    TERMINAL_NOTE.to_owned()
                } else {
                    format!("{TERMINAL_NOTE} Previous detail: {detail}")
                };
                // The stock selected read sanitizes once more after its
                // normalization/terminalization step before serializing.
                detail = super::sanitize(&detail, 500);
            }
            let mut step = json!({"id":id,"title":title,"status":current});
            if !detail.is_empty() {
                step["detail"] = json!(detail);
            }
            steps.push(step);
        }
    }
    if changed {
        rev = rev.checked_add(1).filter(|n| *n <= MAX_REVISION)?;
    }
    Some(json!({"revision":rev,"steps":steps}))
}

pub(super) fn bound_display(record: &mut Map<String, Value>) {
    let completed = record
        .get("status")
        .is_some_and(|status| status == "completed");
    if let Some(raw) = record.remove("plan")
        && let Some(display) = project(raw, completed)
    {
        record.insert("plan".into(), display);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completed_is_skipped_not_passed_and_revision_changes_once() {
        let mut public = json!({"status":"completed","validation":"failed","plan":{"private":"ignore",
            "revision":4,"steps":[{"id":"a","title":"Confirmed","status":"completed"},
            {"title":"Pending work","status":"in_progress","detail":"Waiting on a reply","stdout":"PRIVATE"},
            {"id":"c","title":"Already skipped","status":"skipped","detail":"Original detail"}]}});
        let untouched = public["validation"].clone();
        bound_display(public.as_object_mut().unwrap());
        assert_eq!(public["validation"], untouched);
        assert_eq!(public["status"], "completed");
        assert_eq!(
            public["plan"],
            json!({"revision":5,"steps":[
                {"id":"a","title":"Confirmed","status":"completed"},
                {"id":"step-2","title":"Pending work","status":"skipped","detail":format!("{TERMINAL_NOTE} Previous detail: Waiting on a reply")},
                {"id":"c","title":"Already skipped","status":"skipped","detail":"Original detail"}
            ]})
        );
        let first = public.clone();
        bound_display(public.as_object_mut().unwrap());
        assert_eq!(public, first);
    }

    #[test]
    fn non_success_keeps_step_status_and_uses_original_positions_for_generated_ids() {
        let raw = json!({"revision":"3.8","steps":[null,{"title":"  "},
            {"title":"Still open","status":" BLOCKED ","detail":""},
            {"title":"Review state","status":"unrecognized"}]});
        for state in ["failed", "cancelled", "inactive"] {
            let mut public = json!({"status":state,"plan":raw});
            bound_display(public.as_object_mut().unwrap());
            assert_eq!(
                public["plan"],
                json!({"revision":3,"steps":[
                    {"id":"step-3","title":"Still open","status":"blocked"},
                    {"id":"step-4","title":"Review state","status":"pending"}
                ]})
            );
        }
    }

    #[test]
    fn caps_projection_without_wrapping_or_sending_unknown_fields() {
        assert!(
            project(
                json!({"revision":MAX_REVISION,"steps":[{"title":"X"}]}),
                true
            )
            .is_none()
        );
        assert!(project(json!(["private"]), false).is_none());
        assert_eq!(project(Value::Null, false), Some(Value::Null));
        let many = (0..52)
            .map(|i| json!({"title":format!("Step {i}"),"detail":"x".repeat(500)}))
            .collect::<Vec<_>>();
        let bounded = project(json!({"revision":0,"steps":many}), true).unwrap();
        let out = bounded["steps"].as_array().unwrap();
        assert_eq!(out.len(), 50);
        assert_eq!(out.last().unwrap()["title"], "Step 49");
        assert!(out[0]["detail"].as_str().unwrap().encode_utf16().count() <= 500);
    }
}
