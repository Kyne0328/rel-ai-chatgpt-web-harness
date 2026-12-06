//! Shared canonical transition gate for ordinary tasks. This is state logic only,
//! not authorization, scheduling, Goal Mode, or process/action dispatch.
use serde_json::{Value, json};
const STATUSES: [&str; 11] = [
    "queued",
    "planning",
    "running",
    "waiting_for_approval",
    "blocked",
    "validating",
    "validation_failed",
    "inactive",
    "completed",
    "failed",
    "cancelled",
];
const NEXT: [&[&str]; 11] = [
    &["planning", "running", "inactive", "cancelled"],
    &[
        "running",
        "waiting_for_approval",
        "blocked",
        "validating",
        "validation_failed",
        "inactive",
        "completed",
        "failed",
        "cancelled",
    ],
    &[
        "planning",
        "waiting_for_approval",
        "blocked",
        "validating",
        "validation_failed",
        "inactive",
        "completed",
        "failed",
        "cancelled",
    ],
    &["running", "blocked", "inactive", "failed", "cancelled"],
    &[
        "running",
        "waiting_for_approval",
        "validating",
        "validation_failed",
        "inactive",
        "failed",
        "cancelled",
    ],
    &[
        "planning",
        "running",
        "validation_failed",
        "inactive",
        "completed",
        "failed",
        "cancelled",
    ],
    &[
        "planning",
        "running",
        "blocked",
        "validating",
        "inactive",
        "completed",
        "failed",
        "cancelled",
    ],
    &["planning", "running", "blocked", "validating"],
    &[],
    &[],
    &[],
];

pub fn check(raw: &Value) -> Value {
    let Some(args) = raw.as_object().filter(|m| m.len() == 2) else {
        return json!({"ok":false,"code":"INVALID_TASK_INPUT"});
    };
    let index = |key: &str| {
        args.get(key)
            .and_then(Value::as_str)
            .and_then(|status| STATUSES.iter().position(|allowed| *allowed == status))
    };
    let (Some(current), Some(requested)) = (index("from"), index("to")) else {
        return json!({"ok":false,"code":"INVALID_TASK_INPUT"});
    };
    let (before, after) = (STATUSES[current], STATUSES[requested]);
    if current == requested || NEXT[current].contains(&after) {
        json!({"ok":true,"status":after})
    } else {
        json!({"ok":false,"code":"INVALID_TASK_STATE","message":format!("Invalid task status transition: {before} -> {after}")})
    }
}

/// Plan completion changes only nonterminal steps and increments the plan
/// revision exactly once, independent of the number of changed steps.
pub fn complete_plan(raw: &Value) -> Value {
    let Some(args) = raw.as_object().filter(|m| m.len() == 2) else {
        return json!({"ok":false,"code":"INVALID_TASK_INPUT"});
    };
    let bad = || json!({"ok":false,"code":"INVALID_TASK_PLAN"});
    if args.get("action").and_then(Value::as_str) != Some("completePlan") {
        return bad();
    }
    let Some(plan) = args
        .get("plan")
        .and_then(Value::as_object)
        .filter(|m| m.len() == 2)
    else {
        return bad();
    };
    let Some(revision) = plan
        .get("revision")
        .and_then(Value::as_u64)
        .filter(|n| *n < 9_007_199_254_740_991)
    else {
        return bad();
    };
    let Some(steps) = plan
        .get("steps")
        .and_then(Value::as_array)
        .filter(|a| (1..=30).contains(&a.len()))
    else {
        return bad();
    };
    let safe =
        |s: &str, max| !s.trim().is_empty() && s.len() <= max && !s.chars().any(char::is_control);
    let sanitize = crate::history_tasks::redact_display_text;
    let mut emitted = Vec::with_capacity(steps.len());
    let mut ids = std::collections::BTreeSet::new();
    let mut changed = false;
    for raw_step in steps {
        let Some(step) = raw_step.as_object() else {
            return bad();
        };
        if step
            .keys()
            .any(|k| !matches!(k.as_str(), "id" | "title" | "status" | "detail"))
        {
            return bad();
        }
        let Some(id) = step
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| safe(s, 80) && s.trim() == *s)
        else {
            return bad();
        };
        if sanitize(id) != id || !ids.insert(id) {
            return bad();
        }
        let Some(title) = step
            .get("title")
            .and_then(Value::as_str)
            .filter(|s| safe(s, 300) && s.trim() == *s)
        else {
            return bad();
        };
        let Some(status) = step.get("status").and_then(Value::as_str).filter(|s| {
            matches!(
                *s,
                "pending" | "in_progress" | "blocked" | "completed" | "skipped"
            )
        }) else {
            return bad();
        };
        let mut detail = match step.get("detail") {
            None => None,
            Some(v) => match v.as_str().filter(|s| safe(s, 512) && s.trim() == *s) {
                Some(s) => Some(sanitize(s)),
                None => return bad(),
            },
        };
        let status = if matches!(status, "completed" | "skipped") {
            status
        } else {
            changed = true;
            let note = "Task completed before this step reported a terminal outcome.";
            detail = Some(match detail {
                Some(previous) => format!("{note} Previous detail: {previous}"),
                None => note.into(),
            });
            "skipped"
        };
        let mut normalized = json!({"id":id,"title":sanitize(title),"status":status});
        if let Some(v) = detail {
            normalized["detail"] = json!(v);
        }
        emitted.push(normalized);
    }
    json!({"ok":true,"plan":{"revision":revision+u64::from(changed),"steps":emitted}})
}

/// Scrub user-provided task display labels before persistence or projection.
pub fn redact_label(label: &str) -> String {
    crate::history_tasks::redact_display_text(label)
}
