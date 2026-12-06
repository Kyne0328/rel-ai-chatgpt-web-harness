//! Exact off-page, owner-admitted ordinary cancelled-task Details. No
//! audit file read, trace DTO, reopened task, process capability or writes.
use super::{
    EventOrder, HistoryReply, INACCESSIBLE, Result, UNSUPPORTED, WireScope, canonical_event,
    checked_record, cold_overview, object, public_session, retained_activity_display,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::HashSet;

fn uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
            }
        })
}
fn id(v: &Value) -> Result<&str> {
    v.as_str().filter(|s| uuid(s)).ok_or(UNSUPPORTED)
}
fn empty(v: &Value) -> bool {
    v.is_null() || v == "" || v.as_array().is_some_and(Vec::is_empty)
}
fn utc(db: &Connection, v: &Value) -> Result<i64> {
    cold_overview::utc_ms(db, v)
        .filter(|x| *x > 0)
        .ok_or(UNSUPPORTED)
}
fn iso(db: &Connection, v: &Value) -> Result<i64> {
    v.as_str().filter(|s| s.len() == 24).ok_or(UNSUPPORTED)?;
    utc(db, v)
}

pub(super) fn get(db: &Connection, task: &str) -> Result<Option<HistoryReply>> {
    if !uuid(task) {
        return Ok(None);
    }
    // Only the existing selected row and only when it contains the tagged
    // cancellation receipt family; prior synthetic/legacy codecs stay put.
    let found: Option<(i64, String)> = db
        .query_row(
            "SELECT updated_at_ms,payload FROM task_history WHERE id=?1
          AND CASE WHEN length(CAST(payload AS BLOB))<=131072 AND json_valid(payload)
          THEN json_extract(payload,'$.status')='cancelled' END",
            [task],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|_| INACCESSIBLE)?;
    let Some((stamp, raw)) = found else {
        return Ok(None);
    };
    let row = object(&raw).ok_or(UNSUPPORTED)?;
    let Some(events) = row["events"].as_array() else {
        return Ok(None);
    };
    if !events.iter().any(|e| {
        e["eventType"] == "task.cancellation.committed"
            && e["action"] == "cancel"
            && e["tool"] == "work.cancel"
            && e.get("schemaVersion").is_none()
    }) {
        return Ok(None);
    }
    let checked = checked_record(&raw, task, false)?.ok_or(UNSUPPORTED)?;
    let workspace = row["workspace"]
        .as_str()
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 128
                && s.trim() == *s
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" ._-".contains(&b))
        })
        .ok_or(UNSUPPORTED)?;
    let principal = row["principalFingerprint"]
        .as_str()
        .filter(|s| {
            s.len() == 43
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        })
        .ok_or(UNSUPPORTED)?;
    if stamp <= 0
        || checked["status"] != "cancelled"
        || row["version"].as_u64() != Some(3)
        || row["completionKnown"] != false
        || row["endReason"] != "explicit_cancellation"
        || row["cancellationInitiator"] != "connector_client"
        || row["state"] != "ended"
        || row["validation"] != "not_run"
        || events.len() != 3
        || !cold_overview::no_inline_goal(&row)
        || (!row["mode"].is_null() && row["mode"] != "normal")
        || [
            "activeCalls",
            "failedToolCallCount",
            "failures",
            "changedFileCount",
            "productChangedFileCount",
            "supportArtifactCount",
        ]
        .iter()
        .any(|k| row[*k].as_u64() != Some(0))
        || ["calls", "toolCallCount", "successfulToolCallCount"]
            .iter()
            .any(|k| row[*k].as_u64() != Some(3))
        || [
            "completedAt",
            "backgroundOperation",
            "backgroundOperations",
            "commitHead",
            "commitHeads",
            "summary",
            "resultSummary",
            "errorSummary",
        ]
        .iter()
        .any(|k| !empty(&row[*k]))
        || ["changedFiles", "currentOperations"]
            .iter()
            .any(|k| !row[*k].as_array().is_some_and(Vec::is_empty))
        || ["committed", "pushed", "prDrafted", "changedFilesTruncated"]
            .iter()
            .any(|k| row[*k] != false)
        || row["currentStage"] != "Cancelled"
        || row["terminalReason"] != row["currentActivity"]
        || row["terminalReason"].as_str().is_none_or(|s| s.is_empty())
        || !row["completedAt"].is_null()
        || ["title", "objective"]
            .iter()
            .any(|k| row[*k].as_str().is_none_or(|s| s.trim().is_empty()))
    {
        return Err(UNSUPPORTED);
    }
    let start = iso(db, &row["startedAtIso"])?;
    let end = iso(db, &row["cancelledAt"])?;
    if row["startedAt"].as_i64() != Some(start)
        || iso(db, &row["createdAt"])? != start
        || ["endedAt", "updatedAt", "lastActivityAt"]
            .iter()
            .any(|k| row[*k] != row["cancelledAt"])
        || end < start
        || end - start > 86_400_000
        || row["durationMs"].as_i64() != Some(end - start)
    {
        return Err(UNSUPPORTED);
    }
    let same: bool=db.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_history_summaries s WHERE s.id=?1
         AND s.workspace=?2 AND s.updated_at_ms=?3 AND s.status='cancelled'
         AND CASE WHEN length(CAST(s.payload AS BLOB))<=131072 AND json_valid(s.payload) THEN
            json_extract(s.payload,'$.principalFingerprint')=?4 AND json_extract(s.payload,'$.workspace')=?2
            AND json_extract(s.payload,'$.id')=?1 AND json_extract(s.payload,'$.taskId')=?1
            AND json_extract(s.payload,'$.sessionId')=?1 END)
         AND NOT EXISTS(SELECT 1 FROM state_meta WHERE key IN (?5,?6))",
        params![task,workspace,stamp,principal,format!("chatgpt_goal:{task}"),format!("chatgpt_goal_link:{task}")],
        |r|r.get(0)).map_err(|_|INACCESSIBLE)?;
    if !same {
        return Err(UNSUPPORTED);
    }

    let mut query = db
        .prepare(
            "SELECT event_key,event_index,task_updated_at_ms,event_timestamp,workspace,session_id,
         CASE WHEN length(CAST(payload AS BLOB))<=32768 THEN payload END
         FROM task_history_events WHERE task_id=?1 ORDER BY event_index LIMIT 4",
        )
        .map_err(|_| INACCESSIBLE)?;
    let mut idx = query.query([task]).map_err(|_| INACCESSIBLE)?;
    let mut public = Vec::with_capacity(3);
    let mut hints = Vec::with_capacity(3);
    let mut ids = HashSet::new();
    let mut audit_ids = HashSet::new();
    let mut page_ts = String::new();
    let mut last = start;
    for (i, e) in events.iter().enumerate() {
        let event_id = id(&e["eventId"])?;
        let audit_id = id(&e["auditId"])?;
        let time = if i == 2 { &e["ts"] } else { &e["timestamp"] };
        let ms = iso(db, time)?;
        if !ids.insert(event_id)
            || !audit_ids.insert(audit_id)
            || ms < last
            || ms > end
            || e["taskId"] != task
            || e["workspace"] != workspace
            || e["taskIdentityVersion"].as_u64() != Some(2)
            || e["taskIdExplicit"] != true
            || e["taskHistoryEligible"] != true
            || e["ok"] != true
            || [
                "changedFiles",
                "taskOwnedChangedFiles",
                "externalChangedFiles",
                "possibleChangedFiles",
                "error",
            ]
            .iter()
            .any(|k| !empty(&e[*k]))
            || [
                "taskMutationGeneration",
                "taskWorkspaceGeneration",
                "taskValidatedMutationGeneration",
            ]
            .iter()
            .any(|k| e[*k].as_u64() != Some(0))
        {
            return Err(UNSUPPORTED);
        }
        last = ms;
        let r = idx.next().map_err(|_| INACCESSIBLE)?.ok_or(UNSUPPORTED)?;
        let key: String = r.get(0).map_err(|_| INACCESSIBLE)?;
        let pos: i64 = r.get(1).map_err(|_| INACCESSIBLE)?;
        let generation: i64 = r.get(2).map_err(|_| INACCESSIBLE)?;
        let ts: String = r.get(3).map_err(|_| INACCESSIBLE)?;
        let ws: String = r.get(4).map_err(|_| INACCESSIBLE)?;
        let task_ref: String = r.get(5).map_err(|_| INACCESSIBLE)?;
        let payload: Option<String> = r.get(6).map_err(|_| INACCESSIBLE)?;
        let payload = payload.ok_or(UNSUPPORTED)?;
        if key != format!("id:{event_id}")
            || pos != i as i64
            || generation != stamp
            || time != &json!(ts)
            || ws != workspace
            || task_ref != task
            || object(&payload).as_ref() != Some(e)
        {
            return Err(UNSUPPORTED);
        }
        if i == 0 {
            page_ts = ts;
        }
        if i < 2
            && (!canonical_event(e, task)
                || e["sequence"].as_u64() != Some(i as u64 + 1)
                || e["operationId"] != event_id
                || e["duplicateRequest"] != false
                || e["taskResultFactsEligible"] != true)
        {
            return Err(UNSUPPORTED);
        }
        let value = match i {
            0 if e["eventType"] == "task.started" && e["action"] == "work.begin" => {
                retained_activity_display::clean_scoped_observation(e.clone())?
            }
            1 if e["eventType"] == "task.cancellation.committed"
                && e["action"] == "cancel"
                && e["tool"] == "work.cancel"
                && e["category"] == "tool"
                && e["status"] == "succeeded"
                && e["title"] == "Cancel work session"
                && e["operation"] == "Cancel work session"
                && e["mutationUnknown"] == false
                && e["target"] == json!({"type":"workspace"})
                && e["result"] == json!({"outcome":"Completed successfully","warningCount":0})
                && e["metadata"]["internalOperation"] == "work.cancel"
                && e["metadata"]["publicAction"] == "cancel"
                && e["metadata"]["pathCount"].as_u64() == Some(0)
                && e["metadata"]["changedFileCount"].as_u64() == Some(0)
                && e["summary"] == row["terminalReason"]
                && e["currentActivity"] == row["terminalReason"] =>
            {
                let mut out = json!({"schemaVersion":3,"eventId":event_id,"operationId":event_id,
                    "taskId":task,"sessionId":task,"workspace":workspace,"timestamp":time,"sequence":2,
                    "category":"tool","action":"cancel","status":"succeeded","title":"Cancel work session",
                    "operation":"Cancel work session","tool":"work.cancel","target":{"type":"workspace"},
                    "result":{"outcome":"Completed successfully","warningCount":0},"ok":true,"metadata":{}});
                for k in ["ts", "startedAt"] {
                    iso(db, &e[k])?;
                    out[k] = e[k].clone();
                }
                if let Some(n) = e["ms"].as_u64().filter(|n| *n <= 86_400_000) {
                    out["ms"] = json!(n);
                }
                out
            }
            2 if event_id == audit_id
                && e["eventType"] == "task.cancellation.committed"
                && e["action"] == "cancel"
                && e["tool"] == "work.cancel"
                && e["endReason"] == "explicit_cancellation"
                && e["metadata"].as_object().is_some_and(|m| m.is_empty())
                && [
                    "schemaVersion",
                    "sessionId",
                    "operationId",
                    "status",
                    "timestamp",
                    "category",
                    "sequence",
                    "summary",
                    "result",
                    "target",
                    "taskResultFactsEligible",
                ]
                .iter()
                .all(|k| e.get(*k).is_none()) =>
            {
                json!({"eventId":event_id,"taskId":task,"sessionId":task,"workspace":workspace,
                    "ts":time,"action":"cancel","tool":"work.cancel","ok":true,"metadata":{}})
            }
            _ => return Err(UNSUPPORTED),
        };
        hints.push(EventOrder::from_row(&payload, &value));
        public.push(value);
    }
    if idx.next().map_err(|_| INACCESSIBLE)?.is_some() {
        return Err(UNSUPPORTED);
    }
    let normalized = public_session(checked);
    // Exact allowlist for the existing Overview and Details consumers. No raw
    // correlation, resource/retrieval keys, process/account state or audit DTO.
    let mut session = json!({});
    for k in [
        "id",
        "taskId",
        "sessionId",
        "workspace",
        "title",
        "objective",
        "status",
        "state",
        "validation",
        "completionKnown",
        "startedAt",
        "startedAtIso",
        "createdAt",
        "endedAt",
        "completedAt",
        "cancelledAt",
        "updatedAt",
        "lastActivityAt",
        "durationMs",
        "toolCallCount",
        "successfulToolCallCount",
        "failedToolCallCount",
        "calls",
        "failures",
        "activeCalls",
        "currentOperations",
        "changedFiles",
        "changedFileCount",
        "productChangedFileCount",
        "supportArtifactCount",
        "currentStage",
        "currentActivity",
        "summary",
        "resultSummary",
        "errorSummary",
        "endReason",
        "terminalReason",
        "cancellationInitiator",
        "plan",
    ] {
        if let Some(v) = normalized.get(k) {
            session[k] = v.clone();
        }
    }
    session["events"] = json!(public);
    let dto = json!({"ok":true,"session":session,"activity":{"hasMore":false,"totalCount":3,
        "nextCursor":{"eventTimestamp":page_ts,"taskUpdatedAtMs":stamp,"taskId":task,"eventIndex":0}}});
    Ok(Some(HistoryReply::selected(dto, WireScope::Detail, hints)))
}
