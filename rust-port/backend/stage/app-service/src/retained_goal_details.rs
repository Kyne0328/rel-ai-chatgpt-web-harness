//! Narrow retained Goal display facts for an already qualified closed source.
//! No path discovery, listener, link resolution, actor operation or write.
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rusqlite::{Connection, MAIN_DB, OptionalExtension, params};
use serde_json::{Value, json};

const MAX_TASK: i64 = 1024 * 1024;
const MAX_GOAL: i64 = 32 * 1024;
const MAX_RECEIPT: i64 = 2048;
const MAX_SAFE: u64 = 9_007_199_254_740_991;
const UNVERIFIED_NOTICE: &str =
    "The work session closed before adaptive success criteria were independently verified.";

#[derive(Clone)]
pub(super) struct GoalSelection {
    work: String,
    owner: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Fault {
    InvalidSelection,
    NotSelected,
    Unavailable,
    UnqualifiedSource,
}

type Result<T> = std::result::Result<T, Fault>;

impl From<rusqlite::Error> for Fault {
    fn from(_: rusqlite::Error) -> Self {
        Self::UnqualifiedSource
    }
}

impl GoalSelection {
    /// This is an exact startup-authorized selection, not a request parser.
    /// Never derive the expected owner from the row being authorized.
    pub(super) fn projectless(work: &str, expected_owner: &str) -> Result<Self> {
        let id = work.as_bytes();
        if id.len() != 36
            || !id.iter().enumerate().all(|(i, b)| match i {
                8 | 13 | 18 | 23 => *b == b'-',
                14 => *b == b'4',
                19 => matches!(b, b'8' | b'9' | b'a' | b'b'),
                _ => b.is_ascii_digit() || matches!(b, b'a'..=b'f'),
            })
            || expected_owner.len() != 43
            || !URL_SAFE_NO_PAD
                .decode(expected_owner)
                .is_ok_and(|raw| raw.len() == 32 && URL_SAFE_NO_PAD.encode(raw) == expected_owner)
        {
            return Err(Fault::InvalidSelection);
        }
        Ok(Self {
            work: work.into(),
            owner: expected_owner.into(),
        })
    }
}

/// The caller must pass the main connection from the existing qualified
/// closed DashboardHistory source and recheck its generation after return.
/// This additional local guard refuses writable or unconfined connections.
#[cfg(test)]
pub(super) fn read(db: &Connection, scope: &GoalSelection, requested: &str) -> Result<Value> {
    read_with(db, scope, requested, |_, _, goal| Ok(goal))
}

pub(super) fn read_with<T>(
    db: &Connection,
    scope: &GoalSelection,
    requested: &str,
    project: impl FnOnce(&Connection, &str, Value) -> Result<T>,
) -> Result<T> {
    if requested != scope.work {
        return Err(Fault::NotSelected);
    }
    let query_only: i64 = db.pragma_query_value(None, "query_only", |r| r.get(0))?;
    let trusted_schema: i64 = db.pragma_query_value(None, "trusted_schema", |r| r.get(0))?;
    if !db.is_readonly(MAIN_DB)? || query_only != 1 || trusted_schema != 0 {
        return Err(Fault::UnqualifiedSource);
    }
    let tx = db.unchecked_transaction()?;
    for (name, want) in [("schema_version", "2"), ("extension_schema_version", "6")] {
        if meta(&tx, name, MAX_RECEIPT)?.as_deref() != Some(want) {
            return Err(Fault::UnqualifiedSource);
        }
    }
    let (canonical, view) = selected(&tx, scope)?;
    let view = project(&tx, &canonical, view)?;
    tx.commit()?;
    Ok(view)
}

fn meta(db: &Connection, key: &str, cap: i64) -> Result<Option<String>> {
    Ok(db
        .query_row(
            "SELECT CASE WHEN length(CAST(value AS BLOB)) BETWEEN 1 AND ?2 THEN value END
           FROM main.state_meta WHERE key=?1",
            params![key, cap],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten())
}

fn object(db: &Connection, raw: &str) -> Result<Value> {
    let value: Value = serde_json::from_str(raw).map_err(|_| Fault::Unavailable)?;
    if !value.is_object()
        || db.query_row(
            "SELECT EXISTS(SELECT 1 FROM json_tree(?1) WHERE typeof(key)='text'
           GROUP BY parent,key HAVING COUNT(*)>1)",
            [raw],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Err(Fault::Unavailable);
    }
    Ok(value)
}

fn selected(db: &Connection, scope: &GoalSelection) -> Result<(String, Value)> {
    let (canonical, summary, status) = db
        .query_row(
            "SELECT h.payload,s.payload,s.status FROM main.task_history h
           JOIN main.task_history_summaries s ON s.id=h.id
          WHERE h.id=?1 AND s.workspace='' AND s.updated_at_ms=h.updated_at_ms
            AND h.updated_at_ms BETWEEN 1 AND ?3
            AND length(CAST(h.payload AS BLOB)) BETWEEN 1 AND ?2
            AND length(CAST(s.payload AS BLOB)) BETWEEN 1 AND ?2
            AND s.bytes=length(CAST(h.payload AS BLOB))",
            params![scope.work, MAX_TASK, MAX_SAFE],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?
        .ok_or(Fault::Unavailable)?;
    let task = object(db, &canonical)?;
    let summary = object(db, &summary)?;
    let exact = |row: &Value| {
        row["version"] == 3
            && row["workspace"] == ""
            && row["principalFingerprint"] == scope.owner
            && ["id", "taskId", "sessionId"]
                .iter()
                .all(|k| row[k] == scope.work)
            && row["status"] == status
    };
    if !exact(&task)
        || !exact(&summary)
        || !matches!(status.as_str(), "completed" | "cancelled")
        || task["completionKnown"] != (status == "completed")
        || task["activeCalls"] != 0
        || !["currentOperations", "backgroundOperations"]
            .iter()
            .all(|k| task[k].is_null() || task[k].as_array().is_some_and(Vec::is_empty))
        || !task["backgroundOperation"].is_null()
        || task["plan"]["revision"]
            .as_u64()
            .is_none_or(|n| n == 0 || n > MAX_SAFE)
        || task["plan"]["steps"]
            .as_array()
            .is_none_or(|v| !(1..=50).contains(&v.len()))
    {
        return Err(Fault::Unavailable);
    }
    // Extension 6 preserves the canonical record except the two specific
    // payload shrinks, so a stale or independently rewritten summary is
    // not evidence of authorization or closure.
    let mut expected = task;
    let event = expected["events"]
        .as_array()
        .filter(|v| v.len() == 1 && v[0].is_object())
        .cloned()
        .unwrap_or_default();
    expected["events"] = json!(event);
    expected
        .as_object_mut()
        .expect("validated object")
        .remove("workflowEvidence");
    if summary != expected {
        return Err(Fault::Unavailable);
    }

    let record =
        meta(db, &format!("chatgpt_goal:{}", scope.work), MAX_GOAL)?.ok_or(Fault::Unavailable)?;
    let receipt =
        meta(db, &format!("work_mode:{}", scope.work), MAX_RECEIPT)?.ok_or(Fault::Unavailable)?;
    let has_link = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.state_meta WHERE key=?1)",
        [format!("chatgpt_goal_link:{}", scope.work)],
        |r| r.get::<_, bool>(0),
    )?;
    if has_link {
        return Err(Fault::Unavailable);
    }
    Ok((
        canonical,
        view(scope, &expected, &object(db, &record)?, &object(db, &receipt)?)?,
    ))
}

fn view(scope: &GoalSelection, task: &Value, goal: &Value, receipt: &Value) -> Result<Value> {
    let mode = goal["mode"]
        .as_str()
        .filter(|v| matches!(*v, "goal" | "loop"))
        .ok_or(Fault::Unavailable)?;
    let strategy = goal["strategy"]
        .as_str()
        .filter(|v| matches!(*v, "fixed" | "adaptive"))
        .ok_or(Fault::Unavailable)?;
    let achieved = goal["objectiveAchieved"]
        .as_bool()
        .ok_or(Fault::Unavailable)?;
    let rev = goal["revision"]
        .as_u64()
        .filter(|n| (1..=MAX_SAFE).contains(n))
        .ok_or(Fault::Unavailable)?;
    let empty = |key| goal[key].is_null() || goal[key] == "";
    let off = |key| goal[key].is_null() || goal[key] == false;
    let zero = |key| goal[key].is_null() || goal[key] == 0;
    // Check the retained parent, not a display timestamp inferred from updatedAt.
    // Only the empty-evidence, unfinished, fixed Goal cancellation is supported.
    // The stopped path keeps its existing release semantics (including error redaction).
    let state = match goal["state"].as_str() {
        Some("stopped") => "stopped",
        // Closed Work is not an independently verified objective. Only
        // recognize the released no-evidence adaptive outcome and its
        // built-in message. No stored text or provider data is forwarded.
        Some("completed_unverified")
            if mode == "goal"
                && strategy == "adaptive"
                && !achieved
                && goal["error"] == UNVERIFIED_NOTICE
                && goal["lastDecision"].is_null()
                && goal["achievementEvidence"].is_null()
                && ["lastEvidenceFingerprint", "pauseReason", "lastCommandId", "observedNode"]
                    .into_iter()
                    .all(empty)
                && ["iterationCount", "continuationCount", "helperFailureCount", "noProgressCount",
                    "retryCount", "sentTaskCalls"]
                    .into_iter()
                    .all(zero)
                && task["status"] == "completed"
                && task["state"] == "ended"
                && task["completionKnown"] == true
                && task["validation"] == "not_required"
                && task["endReason"] == "explicit_completion"
                && task["cancelledAt"].is_null()
                && task["completedAt"].is_string()
                && super::date(&task["completedAt"]).is_some()
                && task["endedAt"] == task["completedAt"]
                && task["eventCounterReceipts"] == json!({"version":1,"outcomes":{},"aliases":{}})
                && task["plan"]["steps"].as_array().is_some_and(|steps|
                    steps.iter().all(|step| matches!(step["status"].as_str(), Some("completed" | "skipped")))
                        && steps.iter().any(|step| step["status"] == "completed")) =>
        {
            "completed_unverified"
        }
        Some("cancelled")
            if mode == "goal"
                && strategy == "fixed"
                && !achieved
                && goal.get("error").is_none_or(|v| v == "")
                && goal["lastDecision"].is_null()
                && empty("lastEvidenceFingerprint")
                && empty("pauseReason")
                && task["status"] == "cancelled"
                && task["state"] == "ended"
                && task["completionKnown"] == false
                && task["completedAt"].is_null()
                && super::date(&task["cancelledAt"]).is_some()
                && task["endedAt"] == task["cancelledAt"]
                && (task["endReason"].is_null() || task["endReason"] == ""
                    || task["endReason"] == "explicit_cancellation")
                && task["progress"] == json!({"mode":"indeterminate"})
                && task["eventCounterReceipts"] == json!({"version":1,"outcomes":{},"aliases":{}})
                && task["plan"]["steps"].as_array().is_some_and(|steps|
                    (1..=50).contains(&steps.len())
                        && steps.iter().all(|step| step["status"] == "pending")) => "cancelled",
        _ => return Err(Fault::Unavailable),
    };
    if receipt["workId"] != scope.work
        || receipt["owner"] != scope.owner
        || receipt["requestedMode"] != mode
        || receipt["acceptedAt"].as_u64().is_none_or(|n| n==0 || n>MAX_SAFE)
        || goal["workId"] != scope.work
        || goal["owner"] != scope.owner
        || goal["workspace"] != ""
        || goal["tunnelId"] != ""
        || goal["active"] != false
        || !goal["binding"].is_null()
        || !goal["challenge"].is_null()
        || !goal["discoveryScan"].is_null()
        || !["conversationId", "candidateConversationId", "chatgptProjectId",
            "pendingNode", "pendingPrompt", "unfinishedTurnId"].into_iter().all(empty)
        || !["authRequired","revalidationRequired"].into_iter().all(off)
        || !["nextAttemptAt","pendingTaskCalls","unfinishedTaskCalls"].into_iter().all(zero)
        || !(empty("pauseReason") || goal["pauseReason"]=="user")
        // The release initializes "uncertain" even before any submission.
        // It is only an unknown send with a pending node; all pending fields
        // and identifiers are independently required empty above.
        || !(empty("pendingOutcome") || goal["pendingOutcome"]=="uncertain"
            || goal["pendingOutcome"]=="not_sent")
    {
        return Err(Fault::Unavailable);
    }
    let mut result = json!({
        "ok":true,"work_id":scope.work,"goalActive":false,
        "state":state,"mode":mode,"strategy":strategy,"revision":rev,
        "objectiveAchieved":achieved,"chatLink":{"state":"inactive"},
        "modeAcknowledgement":{"requested":mode,"effective":mode,"readiness":state}
    });
    if state == "completed_unverified" {
        result["error"] = json!(UNVERIFIED_NOTICE);
    }
    if state == "stopped" && strategy == "fixed" {
        // These are recorded Goal facts, not normal Work tool-call counts.
        // Never default a missing/malformed persisted value to zero, derive
        // counts from a plan, or expose a workflow node or provider receipt.
        for key in ["iterationCount", "continuationCount"] {
            if let Some(count) = goal[key].as_u64().filter(|n| *n <= MAX_SAFE) {
                result[key] = json!(count);
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::OpenFlags;
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    const CHOSEN: &str = "0a234bcd-1234-4abc-8def-1234567890ab";
    const OWNER: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

    fn open(path: &Path) -> Connection {
        // Standalone proof uses the same immutable, NOFOLLOW read mode as
        // qualified DashboardHistory; the test driver creates only sealed
        // fixture copies, never invokes the live product settings loader.
        assert!(path.is_absolute());
        let uri = format!("file:{}?immutable=1", path.to_str().unwrap());
        let db = Connection::open_with_flags(
            uri,
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_URI
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .unwrap();
        db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF")
            .unwrap();
        db
    }

    #[test]
    fn validated_startup_scope_is_exact_and_not_a_browser_token() {
        assert!(GoalSelection::projectless(CHOSEN, OWNER).is_ok());
        for id in [
            "plain",
            " ABCD ",
            "0a234bcd-1234-5abc-8def-1234567890ab",
            "0A234bcd-1234-4abc-8def-1234567890ab",
            "0a234bcd-1234-4abc-7def-1234567890ab",
        ] {
            assert_eq!(
                GoalSelection::projectless(id, OWNER).err(),
                Some(Fault::InvalidSelection)
            );
        }
        for owner in [
            "short",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAB",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        ] {
            assert_eq!(
                GoalSelection::projectless(CHOSEN, owner).err(),
                Some(Fault::InvalidSelection)
            );
        }
        let w = Connection::open_in_memory().unwrap();
        let selection = GoalSelection::projectless(CHOSEN, OWNER).unwrap();
        assert_eq!(
            read(&w, &selection, "not the same"),
            Err(Fault::NotSelected)
        );
        assert_eq!(read(&w, &selection, CHOSEN), Err(Fault::UnqualifiedSource));
    }

    #[test]
    fn pending_claims_and_bound_shape_do_not_project_stopped_inactive() {
        let s = GoalSelection::projectless(CHOSEN, OWNER).unwrap();
        let valid = json!({"workId":CHOSEN,"owner":OWNER,"mode":"loop","strategy":"fixed",
            "workspace":"","tunnelId":"","state":"stopped","active":false,"revision":3,
            "objectiveAchieved":false,"binding":null,"pendingOutcome":"uncertain","pendingNode":"",
            "error":"sensitive detail","conversationCorrelation":"unverified metadata","lastDecision":{"secret":"unknown"}});
        let receipt =
            json!({"workId":CHOSEN,"owner":OWNER,"requestedMode":"loop","acceptedAt":1000});
        let out = view(&s, &Value::Null, &valid, &receipt).unwrap();
        assert_eq!(out["chatLink"], json!({"state":"inactive"}));
        assert!(out.get("iterationCount").is_none());
        assert!(out.get("continuationCount").is_none());
        let mut counted = valid.clone();
        counted["iterationCount"] = json!(MAX_SAFE);
        counted["continuationCount"] = json!(0);
        let out = view(&s, &Value::Null, &counted, &receipt).unwrap();
        assert_eq!(out["iterationCount"], MAX_SAFE);
        assert_eq!(out["continuationCount"], 0);
        for invalid in [json!(MAX_SAFE + 1), json!("3"), json!(-1), json!(2.5), json!({})] {
            counted["iterationCount"] = invalid;
            let out = view(&s, &Value::Null, &counted, &receipt).unwrap();
            assert!(out.get("iterationCount").is_none());
            assert_eq!(out["continuationCount"], 0);
        }
        assert!(
            [
                "error",
                "conversationCorrelation",
                "owner",
                "lastDecision",
                "pendingOutcome",
                "tunnelId",
                "activity",
                "trace"
            ]
            .iter()
            .all(|field| out.get(field).is_none())
        );
        for (field, bad) in [
            ("pendingNode", json!("opaque")),
            ("pendingPrompt", json!("private")),
            ("pendingTaskCalls", json!(1)),
            ("unfinishedTaskCalls", json!(1)),
            ("unfinishedTurnId", json!("opaque")),
            ("binding", json!({})),
            ("conversationId", json!({"unusual":true})),
            ("candidateConversationId", json!("opaque")),
            ("chatgptProjectId", json!("opaque")),
            ("nextAttemptAt", json!(1)),
            ("active", json!(true)),
            ("authRequired", json!("false")),
            ("revalidationRequired", json!(true)),
            ("challenge", json!([])),
            ("discoveryScan", json!({})),
            ("pauseReason", json!("binding_invalid")),
            ("pendingOutcome", json!("accepted")),
            ("workspace", json!("private")),
            ("state", json!("finished")),
            ("tunnelId", json!([])),
            ("revision", json!(0)),
            ("objectiveAchieved", json!("false")),
        ] {
            let mut bad_goal = valid.clone();
            bad_goal[field] = bad;
            assert_eq!(
                view(&s, &Value::Null, &bad_goal, &receipt),
                Err(Fault::Unavailable),
                "{field}"
            );
        }
        let mut wrong = receipt.clone();
        wrong["requestedMode"] = json!("normal");
        assert_eq!(view(&s, &Value::Null, &valid, &wrong), Err(Fault::Unavailable));
    }

    #[test]
    fn cancelled_is_an_unachieved_inactive_goal_only_on_its_cancelled_parent() {
        let s = GoalSelection::projectless(CHOSEN, OWNER).unwrap();
        let stamp = "2026-01-03T00:00:00.000Z";
        let parent = json!({"status":"cancelled","state":"ended","completionKnown":false,
            "endedAt":stamp,"cancelledAt":stamp,"progress":{"mode":"indeterminate"},
            "eventCounterReceipts":{"version":1,"outcomes":{},"aliases":{}},
            "plan":{"steps":[{"status":"pending"}]}});
        let goal = json!({"workId":CHOSEN,"owner":OWNER,"mode":"goal","strategy":"fixed",
            "workspace":"","tunnelId":"","state":"cancelled","active":false,"revision":1,
            "objectiveAchieved":false,"binding":null});
        let receipt = json!({"workId":CHOSEN,"owner":OWNER,"requestedMode":"goal","acceptedAt":1000});
        let expected = json!({"ok":true,"work_id":CHOSEN,"state":"cancelled","mode":"goal",
            "strategy":"fixed","revision":1,"objectiveAchieved":false,"goalActive":false,
            "chatLink":{"state":"inactive"},
            "modeAcknowledgement":{"requested":"goal","effective":"goal","readiness":"cancelled"}});
        assert_eq!(view(&s, &parent, &goal, &receipt).unwrap(), expected);
        let mut no_error = goal.clone();
        no_error["error"] = json!("");
        assert_eq!(view(&s, &parent, &no_error, &receipt).unwrap(), expected);
        for (key, bad) in [
            ("state", json!("finished")), ("state", json!("completed_unverified")),
            ("owner", json!("other")), ("active", json!(true)), ("binding", json!({})),
            ("objectiveAchieved", json!(true)), ("strategy", json!("adaptive")),
            ("error", json!("not empty")), ("error", Value::Null), ("error", json!(false)),
            ("lastDecision", json!({})), ("lastEvidenceFingerprint", json!("present")),
            ("pauseReason", json!("user")), ("pendingNode", json!("pending")),
            ("conversationId", json!("bound")), ("pendingTaskCalls", json!(1))
        ] {
            let mut changed = goal.clone();
            changed[key] = bad;
            assert_eq!(view(&s, &parent, &changed, &receipt), Err(Fault::Unavailable), "{key}");
        }
        let mut loop_goal = goal.clone();
        let mut loop_receipt = receipt.clone();
        loop_goal["mode"] = json!("loop");
        loop_receipt["requestedMode"] = json!("loop");
        assert_eq!(view(&s, &parent, &loop_goal, &loop_receipt), Err(Fault::Unavailable));
        for (key, bad) in [
            ("status", json!("completed")), ("state", json!("working")),
            ("completionKnown", json!(true)), ("completedAt", json!(stamp)),
            ("cancelledAt", Value::Null), ("cancelledAt", json!("2026-02-30T00:00:00.000Z")),
            ("endedAt", json!("2026-01-04T00:00:00.000Z")), ("endReason", json!("explicit_completion")),
            ("plan", json!({"steps":[]})), ("plan", json!({"steps":[{"status":"completed"}]})),
            ("progress", json!({"mode":"complete"})), ("eventCounterReceipts", json!({"outcomes":{"a":1}}))
        ] {
            let mut changed = parent.clone();
            changed[key] = bad;
            assert_eq!(view(&s, &changed, &goal, &receipt), Err(Fault::Unavailable), "{key}");
        }
    }

    #[test]
    #[ignore = "requires explicit copies and oracle from replay-retained-goal-details.mjs"]
    fn isolated_stopped_goal_and_loop_match_real_release_dashboard() {
        use crate::dashboard_history::DashboardHistory;
        use Fault::{NotSelected, Unavailable, UnqualifiedSource};
        use std::os::unix::fs::{DirBuilderExt, MetadataExt};
        let root = PathBuf::from(std::env::var_os("RELAI_RETAINED_GOAL_REPLAY").unwrap());
        let source = root.join("closed/durable-state.sqlite");
        let oracle: Value =
            serde_json::from_slice(&fs::read(root.join("oracle.json")).unwrap()).unwrap();
        let owner = oracle["owner"].as_str().unwrap();
        let id = |key| oracle["fixtures"][key].as_str().unwrap();
        let source_bytes = fs::read(&source).unwrap();
        let sealed = DashboardHistory::open_closed_state_dir(source.parent().unwrap()).unwrap();
        assert!(sealed.still_closed());
        let qualified = open(&source);
        for key in ["stopped", "stoppedLoop"] {
            let scope = GoalSelection::projectless(id(key), owner).unwrap();
            assert_eq!(
                read(&qualified, &scope, id(key)).unwrap(),
                oracle["expected"][key]
            );
            assert_eq!(
                read(&qualified, &scope, id("foreignGoal")),
                Err(NotSelected)
            );
            assert_eq!(read(&qualified, &scope, id("missing")), Err(NotSelected));
        }
        let cancelled = id("cancelled");
        let cancelled_scope = GoalSelection::projectless(cancelled, owner).unwrap();
        let projected = read(&qualified, &cancelled_scope, cancelled).unwrap();
        assert_eq!(projected["state"], "cancelled");
        assert_eq!(projected["modeAcknowledgement"]["readiness"], "cancelled");
        assert_eq!(projected["objectiveAchieved"], false);
        for key in [
            "foreignGoal",
            "foreignTask",
            "openLoop",
            "finished",
            "completed_unverified",
            "missing",
        ] {
            let scope = GoalSelection::projectless(id(key), owner).unwrap();
            assert_eq!(read(&qualified, &scope, id(key)), Err(Unavailable), "{key}");
        }
        let work = id("stopped");
        let scope = GoalSelection::projectless(work, owner).unwrap();
        let foreign = GoalSelection::projectless(work, OWNER).unwrap();
        assert_eq!(read(&qualified, &foreign, work), Err(Unavailable));
        let bare = Connection::open_with_flags(&source, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(read(&bare, &scope, work), Err(UnqualifiedSource));
        drop(bare);

        // Each negative uses its own closed copy of the exact baseline
        // SQLite schema, never a repaired source.
        let goal = format!("chatgpt_goal:{work}");
        let mode = format!("work_mode:{work}");
        for (i,(sql,key,want)) in [
            ("DELETE FROM task_history_summaries WHERE id=?1",work,Unavailable),
            ("UPDATE task_history_summaries SET payload=json_set(payload,'$.plan.revision',3) WHERE id=?1",work,Unavailable),
            ("UPDATE task_history_summaries SET bytes=bytes+1 WHERE id=?1",work,Unavailable),
            ("UPDATE task_history_summaries SET updated_at_ms=updated_at_ms+1 WHERE id=?1",work,Unavailable),
            ("UPDATE task_history SET payload=json_set(payload,'$.activeCalls',1) WHERE id=?1",work,Unavailable),
            ("UPDATE task_history SET payload=json_set(payload,'$.workspace','other') WHERE id=?1",work,Unavailable),
            ("UPDATE task_history SET payload=json_set(payload,'$.completionKnown',json('false')) WHERE id=?1",work,Unavailable),
            ("UPDATE state_meta SET value=json_set(value,'$.owner','pretend') WHERE key=?1",&mode,Unavailable),
            ("UPDATE state_meta SET value=json_set(value,'$.workId','other') WHERE key=?1",&mode,Unavailable),
            ("UPDATE state_meta SET value=json_set(value,'$.acceptedAt',0) WHERE key=?1",&mode,Unavailable),
            ("DELETE FROM state_meta WHERE key=?1",&mode,Unavailable),
            ("UPDATE state_meta SET value=json_set(value,'$.mode','loop') WHERE key=?1",&goal,Unavailable),
            ("UPDATE state_meta SET value=json_set(value,'$.active',json('true')) WHERE key=?1",&goal,Unavailable),
            ("UPDATE state_meta SET value='not json' WHERE key=?1",&goal,Unavailable),
            (r#"UPDATE state_meta SET value='{"active":true,'||substr(value,2) WHERE key=?1"#,&goal,Unavailable),
            ("UPDATE state_meta SET value=hex(zeroblob(65536)) WHERE key=?1",&goal,Unavailable),
            ("UPDATE state_meta SET value=json_set(value,'$.pendingNode','opaque') WHERE key=?1",&goal,Unavailable),
            ("UPDATE state_meta SET value='7' WHERE key=?1","extension_schema_version",UnqualifiedSource),
        ].into_iter().enumerate() {
            let copy=root.join(format!("contradiction-{i}.sqlite"));
            fs::copy(&source,&copy).unwrap();
            let tamper=Connection::open(&copy).unwrap();
            assert_eq!(tamper.execute(sql,[key]).unwrap(),1);
            drop(tamper);
            let before=fs::read(&copy).unwrap();
            assert_eq!(read(&open(&copy),&scope,work),Err(want),"{i}");
            assert_eq!(fs::read(&copy).unwrap(),before);
        }
        let linked = root.join("link-marker.sqlite");
        fs::copy(&source, &linked).unwrap();
        let editor = Connection::open(&linked).unwrap();
        editor
            .execute(
                "INSERT INTO state_meta VALUES(?1,'null')",
                [format!("chatgpt_goal_link:{work}")],
            )
            .unwrap();
        drop(editor);
        let before = fs::read(&linked).unwrap();
        assert_eq!(read(&open(&linked), &scope, work), Err(Unavailable));
        assert_eq!(fs::read(&linked).unwrap(), before);
        // The future caller must not pass a re-opened path after the original
        // Dashboard History generation was displaced, even by identical bytes.
        let private = root.join("generation");
        fs::DirBuilder::new().mode(0o700).create(&private).unwrap();
        let selected = private.join("durable-state.sqlite");
        fs::copy(&source, &selected).unwrap();
        assert_eq!(selected.metadata().unwrap().mode() & 0o777, 0o600);
        let seal = DashboardHistory::open_closed_state_dir(&private).unwrap();
        assert!(seal.still_closed());
        fs::rename(&private, root.join("old-generation")).unwrap();
        fs::DirBuilder::new().mode(0o700).create(&private).unwrap();
        fs::copy(&source, &selected).unwrap();
        assert!(!seal.still_closed());
        assert!(sealed.still_closed());
        assert_eq!(fs::read(&source).unwrap(), source_bytes);
    }
}
