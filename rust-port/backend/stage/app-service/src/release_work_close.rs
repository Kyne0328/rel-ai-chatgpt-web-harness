//! Explicit record-only closure for pre-authorized projectless normal Work.
use super::{
    ConfirmedClose, Fault, MAX_REVISION, MAX_ROW, Result, Retained, STATUSES, Scope,
    normalize_steps, progress, read_tx, retained, safe_text, work_begin::existing_mode,
};
#[cfg(target_os = "linux")]
use super::{
    OwnedWorkInvocation, PlanEventFence, TerminalActivityFence,
    plan_event::{self, TerminalEventAction},
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};

#[derive(Clone, Copy)]
enum Action {
    Finish,
    Complete,
    Cancel,
}

#[cfg(target_os = "linux")]
impl From<Action> for TerminalEventAction {
    fn from(action: Action) -> Self {
        match action {
            Action::Finish => Self::Finish,
            Action::Complete => Self::Complete,
            Action::Cancel => Self::Cancel,
        }
    }
}

struct Close<'a> {
    action: Action,
    summary_or_reason: String,
    patch: Option<&'a Value>,
}

impl<'a> Close<'a> {
    fn parse(scope: &Scope, args: &'a Value) -> Result<Self> {
        let obj = args.as_object().ok_or(Fault::InvalidInput)?;
        if args["work_id"] != scope.work {
            return Err(Fault::WorkUnavailable);
        }
        let action = match args["action"].as_str() {
            Some("finish") => Action::Finish,
            Some("complete") => Action::Complete,
            Some("cancel") => Action::Cancel,
            _ => return Err(Fault::Unsupported),
        };
        let allowed: &[&str] = if matches!(action, Action::Cancel) {
            &["action", "work_id", "workspace", "reason"]
        } else {
            &["action", "work_id", "workspace", "summary", "taskProgress"]
        };
        if obj.keys().any(|k| !allowed.contains(&k.as_str()))
            || obj.get("workspace").is_some_and(|v| v.as_str() != Some(""))
        {
            return Err(Fault::InvalidInput);
        }
        let text = |key, cap| {
            obj.get(key)
                .map(|v| {
                    let s = v
                        .as_str()
                        .filter(|s| s.encode_utf16().count() <= cap)
                        .ok_or(Fault::InvalidInput)?;
                    Ok(safe_text(s, cap))
                })
                .transpose()
        };
        let summary_or_reason = if matches!(action, Action::Cancel) {
            text("reason", 500)?
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "Work session cancelled by request.".into())
        } else {
            text("summary", 2000)?
                .filter(|v| !v.is_empty())
                .ok_or(Fault::InvalidInput)?
        };
        let patch = obj.get("taskProgress");
        if let Some(value) = patch {
            let p = value.as_object().ok_or(Fault::InvalidInput)?;
            if p.keys()
                .any(|k| !matches!(k.as_str(), "id" | "status" | "detail"))
                || value["id"]
                    .as_str()
                    .is_none_or(|s| s.is_empty() || s.encode_utf16().count() > 80)
                || value["status"]
                    .as_str()
                    .is_none_or(|s| !STATUSES.contains(&s))
                || p.get("detail")
                    .is_some_and(|v| v.as_str().is_none_or(|s| s.encode_utf16().count() > 500))
            {
                return Err(Fault::InvalidInput);
            }
        }
        Ok(Self {
            action,
            summary_or_reason,
            patch,
        })
    }
}

pub(super) fn exact_normal(tx: &Connection, scope: &Scope, task: &Value) -> Result<()> {
    let mode =
        existing_mode(tx, &format!("work_mode:{}", scope.work))?.ok_or(Fault::WorkUnavailable)?;
    if mode["workId"] != scope.work
        || mode["owner"] != scope.owner
        || mode["requestedMode"] != "normal"
        || mode["acceptedAt"].as_i64().is_none_or(|v| v < 1)
    {
        return Err(Fault::WorkUnavailable);
    }
    let goal = format!("chatgpt_goal:{}", scope.work);
    let goal_exists = tx
        .query_row("SELECT 1 FROM state_meta WHERE key=?", [goal], |r| {
            r.get::<_, i64>(0)
        })
        .optional()
        .map_err(|_| Fault::Persistence)?
        .is_some();
    let empty = |key| task[key].as_array().is_some_and(Vec::is_empty);
    if goal_exists
        || task["activeCalls"] != 0
        || !empty("currentOperations")
        || !empty("changedFiles")
        || task
            .get("backgroundOperation")
            .is_some_and(|v| !v.is_null())
        || task
            .get("backgroundOperations")
            .is_some_and(|v| !v.is_null() && !v.as_array().is_some_and(Vec::is_empty))
    {
        return Err(Fault::Unsupported);
    }
    Ok(())
}

fn advance(revision: u64) -> Result<u64> {
    revision
        .checked_add(1)
        .filter(|n| *n <= MAX_REVISION)
        .ok_or(Fault::InvalidTaskState)
}

fn terminal_plan(row: &Value, patch: Option<&Value>) -> Result<(Value, Value)> {
    let mut steps = normalize_steps(&row["plan"]["steps"])?;
    let mut revision = row["plan"]["revision"]
        .as_u64()
        .ok_or(Fault::InvalidTaskState)?;
    if let Some(p) = patch {
        let id = p["id"].as_str().ok_or(Fault::InvalidInput)?.trim();
        let step = steps
            .iter_mut()
            .find(|s| s["id"] == id)
            .ok_or(Fault::InvalidInput)?;
        let before = step.clone();
        step["status"] = p["status"].clone();
        if let Some(detail) = p["detail"].as_str() {
            let detail = safe_text(detail, 500);
            if detail.is_empty() {
                step.as_object_mut()
                    .ok_or(Fault::Persistence)?
                    .remove("detail");
            } else {
                step["detail"] = json!(detail);
            }
        }
        if *step != before {
            revision = advance(revision)?;
        }
    }
    let label = progress(&steps).2["label"].clone();
    let mut skipped = false;
    for step in &mut steps {
        if step["status"] == "completed" || step["status"] == "skipped" {
            continue;
        }
        let note = "Task completed before this step reported a terminal outcome.";
        let detail = step["detail"].as_str().map_or_else(
            || note.to_owned(),
            |previous| safe_text(&format!("{note} Previous detail: {previous}"), 500),
        );
        step["status"] = json!("skipped");
        step["detail"] = json!(detail);
        skipped = true;
    }
    if skipped {
        revision = advance(revision)?;
    }
    Ok((
        json!({"revision":revision,"steps":steps}),
        json!({"mode":"complete","percentage":100,"label":label}),
    ))
}

fn complete_result(scope: &Scope, summary: &str, action: Action, duplicate: bool) -> Value {
    // The release adds a generic Git-path reassurance even when this Work
    // has no project. This port does not claim repository cleanup or lookup.
    let mut result = json!({
        "ok":true,"work_id":scope.work,"duplicate":duplicate,"completionKnown":true,
        "endReason":"explicit_completion",
        "completionSource":if !duplicate && matches!(action,Action::Complete) {"relai_work:complete"} else {"relai_work:finish"},
        "summary":summary,"validationStatus":"not_required","validationLevel":"","validationAt":"",
        "residualState":"clean",
        "message":if duplicate {"Task was already completed. The original completion result is returned idempotently."}
            else {"Work-session completion accepted for this work_id. Other work sessions remain active and unchanged."}
    });
    if !duplicate {
        result["validationFingerprint"] = json!("");
    }
    result
}

fn cancel_result(
    scope: &Scope,
    reason: &str,
    progress: &Value,
    stamp: Value,
    duplicate: bool,
) -> Value {
    json!({"ok":true,"work_id":scope.work,"status":"cancelled","duplicate":duplicate,
        "endReason":"explicit_cancellation","terminalReason":reason,
        "endedAt":stamp,"cancelledAt":stamp,"progress":progress})
}

fn terminal_label(task: &Value, mode: &str) -> Option<String> {
    let p = &task["progress"];
    if p["mode"] != mode {
        return None;
    }
    p["label"].as_str().map(|s| safe_text(s, 120))
}

pub(super) fn terminal_progress(task: &Value) -> Option<Value> {
    match task["status"].as_str()? {
        "completed" => Some(
            json!({"mode":"complete","percentage":100,"label":terminal_label(task,"complete")?}),
        ),
        "cancelled" => {
            let steps = normalize_steps(&task["plan"]["steps"]).ok()?;
            let mut p = progress(&steps).2;
            p["percentage"] = json!(p["percentage"].as_u64()?.min(99));
            Some(p)
        }
        _ => None,
    }
}

fn duplicate(scope: &Scope, row: &Value, input: &Close<'_>) -> Result<Option<Value>> {
    if row["status"] == "planning" && row["completionKnown"] != true {
        return Ok(None);
    }
    match input.action {
        Action::Cancel
            if row["status"] == "cancelled"
                && row["endReason"] == "explicit_cancellation"
                && row["completionKnown"] != true =>
        {
            let reason = row["terminalReason"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or(Fault::InvalidTaskState)?;
            let ended = row["endedAt"]
                .as_str()
                .filter(|s| plausible_iso(s))
                .ok_or(Fault::InvalidTaskState)?;
            let progress = terminal_progress(row).ok_or(Fault::InvalidTaskState)?;
            Ok(Some(cancel_result(
                scope,
                &safe_text(reason, 500),
                &progress,
                json!(ended),
                true,
            )))
        }
        Action::Finish | Action::Complete
            if row["status"] == "completed"
                && row["completionKnown"] == true
                && row["endReason"] == "explicit_completion"
                && row["validation"] == "not_required"
                && input.patch.is_none() =>
        {
            let summary = row["resultSummary"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or(Fault::InvalidTaskState)?;
            Ok(Some(complete_result(
                scope,
                &safe_text(summary, 2000),
                input.action,
                true,
            )))
        }
        _ => Err(Fault::InvalidTaskState),
    }
}

pub(super) fn plausible_iso(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() == 24
        && b.iter().enumerate().all(|(i, byte)| match i {
            4 | 7 => *byte == b'-',
            10 => *byte == b'T',
            13 | 16 => *byte == b':',
            19 => *byte == b'.',
            23 => *byte == b'Z',
            _ => byte.is_ascii_digit(),
        })
}

fn persist_terminal(
    tx: &Connection,
    scope: &Scope,
    row: &Retained,
    new: &Value,
    stamp: i64,
) -> Result<Retained> {
    let expected = serde_json::to_string(new).map_err(|_| Fault::Persistence)?;
    if expected.len() as i64 > MAX_ROW
        || tx
            .execute(
                "UPDATE task_history SET updated_at_ms=?1,payload=?2 WHERE id=?3 AND payload=?4",
                params![stamp, expected, scope.work, row.serialized],
            )
            .map_err(|_| Fault::Persistence)?
            != 1
    {
        return Err(Fault::Persistence);
    }
    let committed = retained(tx, scope).map_err(|_| Fault::Persistence)?;
    if committed.serialized != expected {
        return Err(Fault::Persistence);
    }
    Ok(committed)
}

#[derive(Default)]
struct TerminalActivity<'a>(
    #[cfg(target_os = "linux")] Option<(&'a PlanEventFence, OwnedWorkInvocation)>,
    #[cfg(not(target_os = "linux"))] std::marker::PhantomData<&'a ()>,
);

struct CloseResponse {
    value: Value,
    feedback: Option<ConfirmedClose>,
    #[cfg(target_os = "linux")]
    events: Option<TerminalActivityFence>,
}

/// Handle one explicit, trusted local user's released terminal action. This
/// is not registered in status/plan dispatch and performs no OS/process work.
pub fn close(db: &mut Connection, scope: &Scope, args: &Value) -> Result<Value> {
    close_impl(db, scope, args, false, TerminalActivity::default()).map(|response| response.value)
}

#[cfg(target_os = "linux")]
pub(crate) fn close_owned(
    db: &mut Connection,
    scope: &Scope,
    args: &Value,
    activity: Option<(&PlanEventFence, OwnedWorkInvocation)>,
) -> Result<(Value, Option<ConfirmedClose>, Option<TerminalActivityFence>)> {
    close_impl(db, scope, args, true, TerminalActivity(activity))
        .map(|response| (response.value, response.feedback, response.events))
}

fn close_impl(
    db: &mut Connection,
    scope: &Scope,
    args: &Value,
    feedback: bool,
    activity: TerminalActivity,
) -> Result<CloseResponse> {
    let input = Close::parse(scope, args)?;
    let tx = read_tx(db, TransactionBehavior::Immediate)?;
    let row = retained(&tx, scope)?;
    exact_normal(&tx, scope, &row.value)?;
    if let Some(result) = duplicate(scope, &row.value, &input)? {
        let proof = if feedback && row.summary_terminal_matches {
            ConfirmedClose::from(&row.value, &row.value, row.updated, true)
        } else {
            None
        };
        tx.commit().map_err(|_| Fault::Persistence)?;
        return Ok(CloseResponse {
            value: result,
            feedback: proof,
            #[cfg(target_os = "linux")]
            events: None,
        });
    }
    #[cfg(target_os = "linux")]
    let eligible_event = activity.0.filter(|(prior, _)| prior.can_record_terminal());
    #[cfg(target_os = "linux")]
    if eligible_event.is_some() {
        plan_event::eligible(&tx, scope, &row)?;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = activity;
    let (now, iso): (i64,String) = tx.query_row(
        "SELECT CAST(unixepoch('subsec')*1000 AS INTEGER), strftime('%Y-%m-%dT%H:%M:%fZ','now')",
        [], |r| Ok((r.get(0)?,r.get(1)?)),
    ).map_err(|_| Fault::Persistence)?;
    let stamp = now.max(row.updated.saturating_add(1));
    let mut new = row.value.clone();
    new["endedAt"] = json!(iso);
    new["updatedAt"] = json!(iso);
    new["lastActivityAt"] = json!(iso);
    new["lastOutcome"] = json!("succeeded");
    new["state"] = json!("ended");
    new["currentActivity"] = json!(safe_text(&input.summary_or_reason, 500));
    let result = match input.action {
        Action::Cancel => {
            new["status"] = json!("cancelled");
            new["currentStage"] = json!("Cancelled");
            new["lastTool"] = json!("work.cancel");
            new["completionKnown"] = json!(false);
            new["endReason"] = json!("explicit_cancellation");
            new["terminalReason"] = json!(input.summary_or_reason);
            new["cancelledAt"] = json!(iso);
            new["completedAt"] = Value::Null;
            let p = terminal_progress(&new).ok_or(Fault::InvalidTaskState)?;
            new["progress"] = p.clone();
            cancel_result(scope, &input.summary_or_reason, &p, json!(now), false)
        }
        Action::Finish | Action::Complete => {
            let (plan, p) = terminal_plan(&row.value, input.patch)?;
            new["status"] = json!("completed");
            new["currentStage"] = json!("Completing task session");
            new["lastTool"] = json!("work.finish");
            new["completionKnown"] = json!(true);
            new["endReason"] = json!("explicit_completion");
            new["summary"] = json!(input.summary_or_reason);
            new["resultSummary"] = json!(input.summary_or_reason);
            new["validation"] = json!("not_required");
            new["completedAt"] = json!(iso);
            new["cancelledAt"] = Value::Null;
            new["plan"] = plan;
            new["progress"] = p;
            complete_result(scope, &input.summary_or_reason, input.action, false)
        }
    };
    let confirmed = persist_terminal(&tx, scope, &row, &new, stamp)?;
    #[cfg(target_os = "linux")]
    let (confirmed, events) = if let Some((prior, op)) = eligible_event {
        let (closed, event) = plan_event::record_after_close_cas(
            &tx,
            scope,
            confirmed,
            prior,
            input.action.into(),
            op,
        )?;
        (closed, Some(event))
    } else {
        (confirmed, None)
    };
    let proof = if feedback && confirmed.summary_terminal_matches && confirmed.updated == stamp {
        ConfirmedClose::from(&row.value, &confirmed.value, stamp, false)
            .map(|proof| proof.with_rollover_snapshot(&confirmed))
    } else {
        None
    };
    tx.commit().map_err(|_| Fault::Persistence)?;
    Ok(CloseResponse {
        value: result,
        feedback: proof,
        #[cfg(target_os = "linux")]
        events,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    #[test]
    fn closure_wire_has_no_process_or_goal_capability() {
        let scope = Scope::projectless("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", "local-work")
            .unwrap();
        for args in [
            json!({"action":"stop","work_id":"local-work"}),
            json!({"action":"goal_stop","work_id":"local-work"}),
            json!({"action":"finish","work_id":"local-work","summary":"Reviewed","command":"ignored?"}),
            json!({"action":"cancel","work_id":"local-work","workspace":"not-projectless"}),
            json!({"action":"complete","work_id":"other-work","summary":"Reviewed"}),
            json!({"action":"finish","work_id":"local-work","summary":" "}),
        ] {
            assert!(Close::parse(&scope, &args).is_err());
        }
    }

    fn comparable(value: &Value) -> Value {
        let mut v = value.clone();
        let obj = v.as_object_mut().unwrap();
        for k in ["message", "endedAt", "cancelledAt"] {
            obj.remove(k);
        }
        v
    }

    #[test]
    #[ignore = "needs exact isolated actual release copies from replay-release-work-close.mjs"]
    fn released_manual_closure_and_restarted_receipts() {
        let root = PathBuf::from(std::env::var_os("RELAI_RELEASE_WORK_CLOSE_REPLAY").unwrap());
        let data: Value =
            serde_json::from_slice(&fs::read(root.join("close-oracle.json")).unwrap()).unwrap();
        let open = |p: &Path| {
            Connection::open_with_flags(
                p,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
                    | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )
            .unwrap()
        };
        for case in data["cases"].as_array().unwrap() {
            let name = case["request"]["action"].as_str().unwrap();
            let path = root.join(name).join("owned/durable-state.sqlite");
            let mut copy = open(&path);
            let id = case["request"]["work_id"].as_str().unwrap();
            let scope = Scope::projectless(data["owner"].as_str().unwrap(), id).unwrap();
            let before = fs::read(&path).unwrap();
            assert_eq!(
                super::super::call(&mut copy, &scope, &case["request"]),
                Err(Fault::Unsupported)
            );
            let foreign =
                Scope::projectless(data["owner"].as_str().unwrap(), "other-work").unwrap();
            assert_eq!(
                close(&mut copy, &foreign, &case["request"]),
                Err(Fault::WorkUnavailable)
            );
            if name != "cancel" {
                let mut invalid = case["request"].clone();
                invalid["taskProgress"] = json!({"id":"missing","status":"completed"});
                assert_eq!(close(&mut copy, &scope, &invalid), Err(Fault::InvalidInput));
            }
            assert_eq!(fs::read(&path).unwrap(), before);
            let actual = close(&mut copy, &scope, &case["request"]).unwrap();
            assert_eq!(comparable(&actual), comparable(&case["first"]));
            assert!(actual.get("processCleanup").is_none());
            if name == "cancel" {
                assert_eq!(actual["endedAt"], actual["cancelledAt"]);
                assert!(actual["endedAt"].as_i64().unwrap() > 0);
            }
            let committed = fs::read(&path).unwrap();
            drop(copy);

            let mut copy = open(&path);
            let retry = close(&mut copy, &scope, &case["retry"]).unwrap();
            assert_eq!(comparable(&retry), comparable(&case["duplicate"]));
            if name == "cancel" {
                assert_eq!(retry["endedAt"], retry["cancelledAt"]);
                assert!(plausible_iso(retry["endedAt"].as_str().unwrap()));
            }
            let view = super::super::session(&mut copy, &scope).unwrap();
            for key in [
                "plan",
                "status",
                "progress",
                "completionKnown",
                "currentStage",
                "currentActivity",
                "validation",
                "endReason",
            ] {
                assert_eq!(view[key], case["row"][key], "{name} {key}");
            }
            let opposite = if name == "cancel" { "finish" } else { "cancel" };
            let mut request = json!({"action":opposite,"work_id":id});
            if opposite == "finish" {
                request["summary"] = json!("no more work");
            }
            assert_eq!(
                close(&mut copy, &scope, &request),
                Err(Fault::InvalidTaskState)
            );
            assert_eq!(fs::read(&path).unwrap(), committed);

            let rollback_path = root.join(name).join("rollback.sqlite");
            let mut rollback = open(&rollback_path);
            rollback
                .execute_batch("DROP TRIGGER task_history_summaries_after_update;")
                .unwrap();
            let stable = fs::read(&rollback_path).unwrap();
            assert_eq!(
                close(&mut rollback, &scope, &case["request"]),
                Err(Fault::Persistence)
            );
            assert_eq!(fs::read(&rollback_path).unwrap(), stable);
        }
    }
}
