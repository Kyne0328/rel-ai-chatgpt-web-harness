//! Selected, read-only display subset of the real 1.3.0 Dashboard session.
use super::{Fault, Result, Scope, plan_view, progress, read_tx, retained, safe_text, work_close};
use rusqlite::{Connection, TransactionBehavior};
use serde_json::{Value, json};
use std::collections::HashSet;

const MAX_JSON_BYTES: usize = 192 * 1024;

// No structured paths or credentials are projected. Be conservative about
// manually entered display text as well: paths/URIs and long opaque tokens
// don't belong in this restricted Dashboard view. Manual Work admission and
// persistence are unchanged; only this distinct display omits the text.
pub(super) fn display(raw: &str, cap: usize) -> String {
    let lower = raw.to_ascii_lowercase();
    if raw.contains(['/', '\\'])
        || ["%2f", "%5c", "file:", "https:", "http:"]
            .iter()
            .any(|part| lower.contains(part))
        || raw.split_whitespace().any(|word| {
            let b = word.as_bytes();
            b.len() >= 32 || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
        })
    {
        "[redacted]".into()
    } else {
        safe_text(raw, cap)
    }
}

fn projected_plan(task: &Value) -> Result<Value> {
    let plan = plan_view(task)?;
    let steps = plan["steps"].as_array().ok_or(Fault::WorkUnavailable)?;
    let mut ids = HashSet::new();
    let natural_ids = steps.iter().all(|step| {
        step["id"].as_str().is_some_and(|id| {
            id.len() < 32
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
                && ids.insert(id)
        })
    });
    let steps: Vec<Value> = steps.iter().enumerate().map(|(index, step)| {
        let id = if natural_ids {
            step["id"].clone()
        } else {
            json!(format!("step-{}", index + 1))
        };
        let mut row = json!({"id":id,"title":display(step["title"].as_str().unwrap_or(""),300),"status":step["status"]});
        if let Some(detail) = step["detail"].as_str() {
            row["detail"] = json!(display(detail, 500));
        }
        row
    }).collect();
    Ok(json!({"revision": plan["revision"],"steps": steps}))
}

// The selected Work writer uses canonical UTC ISO-8601 milliseconds. Do
// not feed loose strings to Date.parse or use the read's wall clock/mtime.
fn canonical_millis(text: &str) -> Option<u64> {
    let b = text.as_bytes();
    if b.len() != 24
        || [
            (4, b'-'),
            (7, b'-'),
            (10, b'T'),
            (13, b':'),
            (16, b':'),
            (19, b'.'),
            (23, b'Z'),
        ]
        .into_iter()
        .any(|(i, c)| b[i] != c)
    {
        return None;
    }
    let num = |start: usize, end: usize| -> Option<u64> {
        b[start..end].iter().try_fold(0, |n, &c| {
            c.is_ascii_digit().then(|| n * 10 + u64::from(c - b'0'))
        })
    };
    let year = num(0, 4)?;
    let month = num(5, 7)? as usize;
    let (day, hour, min, sec, ms) = (
        num(8, 10)?,
        num(11, 13)?,
        num(14, 16)?,
        num(17, 19)?,
        num(20, 23)?,
    );
    if year < 1970 || !(1..=12).contains(&month) || hour > 23 || min > 59 || sec > 59 {
        return None;
    }
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days = [
        31,
        28 + u64::from(leap),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1..=days[month - 1]).contains(&day) {
        return None;
    }
    let leaps_through = |y: u64| y / 4 - y / 100 + y / 400;
    let days_since = 365 * (year - 1970) + leaps_through(year - 1) - leaps_through(1969)
        + days[..month - 1].iter().sum::<u64>()
        + day
        - 1;
    let epoch = ((days_since * 24 + hour) * 3600 + min * 60 + sec) * 1000 + ms;
    (epoch > 0).then_some(epoch)
}

fn recorded_clock<'a>(task: &'a Value, key: &str) -> Result<Option<(&'a str, u64)>> {
    if task[key].is_null() {
        return Ok(None);
    }
    task[key]
        .as_str()
        .and_then(|iso| canonical_millis(iso).map(|ms| (iso, ms)))
        .map(Some)
        .ok_or(Fault::WorkUnavailable)
}

fn project_clock(task: &Value, result: &mut Value) -> Result<()> {
    let created = recorded_clock(task, "createdAt")?;
    let ended = recorded_clock(task, "endedAt")?;
    if let Some((iso, ms)) = created {
        // For this ordinary attachment Begin records one instant under its
        // start aliases. Aliases may be absent but cannot contradict it.
        if (!task["startedAt"].is_null() && task["startedAt"].as_u64() != Some(ms))
            || (!task["startedAtIso"].is_null() && task["startedAtIso"].as_str() != Some(iso))
            || ended.is_some_and(|(_, finish)| finish < ms)
        {
            return Err(Fault::WorkUnavailable);
        }
        result["createdAt"] = json!(iso);
    }
    if let Some((iso, _)) = ended {
        result["endedAt"] = json!(iso);
    }
    Ok(())
}

pub(super) fn full_session(task: &Value, scope: &Scope) -> Result<Value> {
    let status = task["status"].as_str().ok_or(Fault::WorkUnavailable)?;
    let mut result = json!({"id":scope.work,"sessionId":scope.work,"taskId":scope.work,"workspace":"",
        "status":status,"plan":projected_plan(task)?,"completionKnown":task["completionKnown"]});
    let (state, p) = match status {
        "planning"
            if task["completionKnown"] == false
                && task["state"] == "waiting"
                && task["validation"] == "not_run"
                && task["endedAt"].is_null() =>
        {
            let steps = result["plan"]["steps"]
                .as_array()
                .ok_or(Fault::WorkUnavailable)?;
            ("waiting", progress(steps).2)
        }
        "completed"
            if task["completionKnown"] == true
                && task["state"] == "ended"
                && task["endReason"] == "explicit_completion"
                && task["validation"] == "not_required"
                && task["completedAt"].is_string()
                && task["completedAt"] == task["endedAt"]
                && task["cancelledAt"].is_null() =>
        {
            result["endReason"] = json!("explicit_completion");
            (
                "ended",
                work_close::terminal_progress(task).ok_or(Fault::WorkUnavailable)?,
            )
        }
        "cancelled"
            if task["completionKnown"] == false
                && task["state"] == "ended"
                && task["endReason"] == "explicit_cancellation"
                && task["validation"] == "not_run"
                && task["cancelledAt"].is_string()
                && task["cancelledAt"] == task["endedAt"]
                && task["completedAt"].is_null() =>
        {
            result["endReason"] = json!("explicit_cancellation");
            result["terminalReason"] = json!(display(
                task["terminalReason"]
                    .as_str()
                    .ok_or(Fault::WorkUnavailable)?,
                500
            ));
            (
                "ended",
                work_close::terminal_progress(task).ok_or(Fault::WorkUnavailable)?,
            )
        }
        _ => return Err(Fault::WorkUnavailable),
    };
    // The stock Tasks model treats a planning status as actively running
    // when no runtime state is supplied. Emit only the already validated
    // phase, not active operation counts, tool records or event payloads.
    result["state"] = json!(state);
    result["progress"] = p;
    let label = result["progress"]["label"]
        .as_str()
        .ok_or(Fault::WorkUnavailable)?;
    result["progress"]["label"] = json!(display(label, 500));
    result["validation"] = task["validation"].clone();
    // Validate the exact recorded clock and chronology first. Then expose
    // only the relevant recorded terminal marker used by Task Info. The
    // status branches above require that marker to match the recorded end.
    // Do not derive a duration or backfill a missing value.
    project_clock(task, &mut result)?;
    if let Some(key) = match status {
        "completed" => Some("completedAt"),
        "cancelled" => Some("cancelledAt"),
        _ => None,
    } {
        result[key] = task[key].clone();
    }
    for (key, cap) in [
        ("title", 160),
        ("objective", 500),
        ("currentStage", 200),
        ("currentActivity", 500),
        ("summary", 2000),
        ("resultSummary", 2000),
    ] {
        result[key] = json!(display(task[key].as_str().unwrap_or_default(), cap));
    }
    if serde_json::to_vec(&result)
        .map_err(|_| Fault::Persistence)?
        .len()
        > MAX_JSON_BYTES
    {
        return Err(Fault::WorkUnavailable);
    }
    Ok(result)
}

pub(crate) fn selected(db: &mut Connection, scope: &Scope) -> Result<Value> {
    // Receipt, canonical row, maintained summary and presentation are one
    // explicitly deferred read. This reader cannot reconcile or write Work.
    let tx = read_tx(db, TransactionBehavior::Deferred)?;
    let row = retained(&tx, scope)?;
    work_close::exact_normal(&tx, scope, &row.value)?;
    let view = full_session(&row.value, scope)?;
    tx.commit().map_err(|_| Fault::Persistence)?;
    Ok(view)
}

/// Prove only the missing-project Changes outcome. Never resolve a project,
/// inspect integrity payloads, return a filename, or invoke Git.
pub(crate) fn verify_projectless_changes(db: &mut Connection, scope: &Scope) -> Result<()> {
    let tx = read_tx(db, TransactionBehavior::Deferred)?;
    let row = retained(&tx, scope)?;
    work_close::exact_normal(&tx, scope, &row.value)?;
    let task = &row.value;
    if tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM main.task_integrity_tasks WHERE task_id=?1)",
            [&scope.work],
            |r| r.get::<_, bool>(0),
        )
        .map_err(|_| Fault::Persistence)?
        || ![
            "changedFileCount",
            "productChangedFileCount",
            "supportArtifactCount",
        ]
        .into_iter()
        .all(|key| task[key].is_null() || task[key] == 0)
        || !(task["changedFilesTruncated"].is_null() || task["changedFilesTruncated"] == false)
        || !(task["commitHead"].is_null() || task["commitHead"] == "")
        || !["commitHeads", "workflowEvidence"]
            .into_iter()
            .all(|key| task[key].is_null() || task[key].as_array().is_some_and(Vec::is_empty))
    {
        return Err(Fault::WorkUnavailable);
    }
    full_session(task, scope)?;
    tx.commit().map_err(|_| Fault::Persistence)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_labels_do_not_export_paths_tokens_duplicate_step_ids_or_actor_fields() {
        let scope =
            Scope::projectless("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", "known").unwrap();
        let row = json!({
            "status":"planning","state":"waiting","completionKnown":false,"validation":"not_run",
            "title":"Keep my title","objective":"Read C:\\Profile\\task.db",
            "plan":{"revision":1,"steps":[{"id":"same","title":"Inspect regular checklist","status":"completed"},
                {"id":"same","title":"Review ../../secret/data","detail":"refer to 0123456789ABCDEF0123456789ABCDEF32",
                 "status":"in_progress"}]},
            "currentStage":"Following task plan","currentActivity":"See file%3A%2F%2Frestricted",
            "tool":"actor","principalFingerprint":"private","correlation":{"foo":"secret"},
            "changedFiles":["/home/private/path"]
        });
        let public = full_session(&row, &scope).unwrap();
        assert_eq!(public["id"], "known");
        assert_eq!(public["state"], "waiting");
        assert!(public.get("activeCalls").is_none());
        assert_eq!(public["title"], "Keep my title");
        assert_eq!(public["objective"], "[redacted]");
        assert_eq!(public["currentActivity"], "[redacted]");
        assert_eq!(public["plan"]["steps"][0]["id"], "step-1");
        assert_eq!(public["plan"]["steps"][1]["id"], "step-2");
        assert_eq!(public["plan"]["steps"][1]["title"], "[redacted]");
        assert_eq!(public["plan"]["steps"][1]["detail"], "[redacted]");
        assert_eq!(public["progress"]["label"], "Step 2 of 2: [redacted]");
        assert!(
            [
                "tool",
                "principalFingerprint",
                "correlation",
                "changedFiles",
                "goalMode",
                "events"
            ]
            .iter()
            .all(|field| public.get(field).is_none())
        );
    }

    #[test]
    fn contradictory_terminal_state_is_not_reported_as_a_receipt() {
        let scope =
            Scope::projectless("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", "known").unwrap();
        let row = json!({"status":"completed","state":"ended","completionKnown":true,"validation":"not_required",
            "endReason":"explicit_completion","cancelledAt":"not-null","endedAt":"stamp","completedAt":"stamp",
            "plan":{"revision":1,"steps":[{"id":"done","title":"Read checklist","status":"completed"}]}});
        assert_eq!(full_session(&row, &scope), Err(Fault::WorkUnavailable));
    }

    #[test]
    fn selected_terminal_clock_only_reports_the_matching_lifecycle_marker() {
        let scope =
            Scope::projectless("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", "known").unwrap();
        const START: &str = "2024-02-29T09:01:02.003Z";
        const END: &str = "2024-02-29T09:01:04.015Z";
        for (status, required, validation, reason, field, opposite) in [
            (
                "completed",
                true,
                "not_required",
                "explicit_completion",
                "completedAt",
                "cancelledAt",
            ),
            (
                "cancelled",
                false,
                "not_run",
                "explicit_cancellation",
                "cancelledAt",
                "completedAt",
            ),
        ] {
            let mut task = json!({"status":status,"state":"ended","completionKnown":required,
                "validation":validation,"endReason":reason,"createdAt":START,"endedAt":END,
                "progress":{"mode":"complete","label":"Fixture complete"},
                "plan":{"revision":1,"steps":[{"id":"done","title":"Read checklist","status":"completed"}]}});
            task[field] = json!(END);
            if status == "cancelled" {
                task["terminalReason"] = json!("Stopped by owner");
            }
            let projected = full_session(&task, &scope).unwrap();
            assert_eq!(projected["endedAt"], END);
            assert_eq!(projected[field], END);
            assert!(projected.get(opposite).is_none());
            assert!(projected.get("startedAt").is_none());
            assert!(projected.get("durationMs").is_none());
            assert_eq!(projected["validation"], validation);
        }
    }

    #[test]
    fn dashboard_clocks_keep_only_recorded_valid_start_and_terminal_boundary() {
        const CREATED: &str = "2024-02-29T09:01:02.003Z";
        const ENDED: &str = "2024-02-29T09:01:04.015Z";
        let millis = 1_709_197_262_003_u64;
        assert_eq!(canonical_millis(CREATED), Some(millis));
        assert_eq!(canonical_millis(ENDED), Some(millis + 2_012));
        let mut out = json!({});
        let row = json!({"createdAt":CREATED,"startedAt":millis,"startedAtIso":CREATED,
            "endedAt":ENDED,"completedAt":ENDED,"updatedAt":ENDED,"durationMs":42});
        project_clock(&row, &mut out).unwrap();
        assert_eq!(out, json!({"createdAt":CREATED,"endedAt":ENDED}));

        out = json!({});
        project_clock(
            &json!({"startedAt":millis,"startedAtIso":CREATED,
            "endedAt":null,"updatedAt":ENDED,"durationMs":42}),
            &mut out,
        )
        .unwrap();
        assert_eq!(out, json!({}));
        for wrong in [
            json!({"createdAt":"2023-02-29T09:01:02.003Z"}),
            json!({"createdAt":"2024-02-29T24:00:00.000Z"}),
            json!({"createdAt":"2024-02-29T09:01:02.003+0000"}),
            json!({"createdAt":"2024-00-01T00:00:00.000Z"}),
            json!({"createdAt":"/private/deceptive/timestamp"}),
            json!({"createdAt":CREATED,"startedAt":millis+1}),
            json!({"createdAt":CREATED,"startedAtIso":ENDED}),
            json!({"createdAt":ENDED,"endedAt":CREATED}),
            json!({"createdAt":CREATED,"endedAt":9}),
        ] {
            assert_eq!(project_clock(&wrong, &mut out), Err(Fault::WorkUnavailable));
        }
    }
}
