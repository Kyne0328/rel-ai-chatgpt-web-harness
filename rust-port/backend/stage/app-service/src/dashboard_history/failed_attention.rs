//! Quiet unfinished ordinary Work with an actual recorded failed validation.
//! A static selected display on an already admitted sealed History cut only.
use super::{
    EventOrder, HistoryReply, INACCESSIBLE, Result, UNSUPPORTED, WireScope, canonical_event,
    checked_record, cold_overview, object,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

const IDLE_MS: i64 = 5 * 60 * 1000;
const FAILURE: &str = "relai_validate returned ok:false";

pub(super) struct Projection {
    public: Value,
    entries: Vec<Value>,
    hints: Vec<EventOrder>,
    cursor: Value,
}

fn none(v: &Value) -> bool {
    v.is_null() || v == "" || v.as_array().is_some_and(Vec::is_empty)
}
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
fn uid(v: &Value) -> Result<&str> {
    v.as_str().filter(|s| uuid(s)).ok_or(UNSUPPORTED)
}
fn iso(db: &Connection, v: &Value) -> Result<i64> {
    v.as_str().filter(|s| s.len() == 24).ok_or(UNSUPPORTED)?;
    cold_overview::utc_ms(db, v)
        .filter(|n| *n > 0)
        .ok_or(UNSUPPORTED)
}
fn fingerprint(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| {
        s.len() == 43
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
    })
}

impl Projection {
    pub(super) fn admit(
        db: &Connection,
        raw: &str,
        task: &str,
        scope: Option<&str>,
        stamp: i64,
        index_count: Option<i64>,
        now: i64,
    ) -> Result<Self> {
        if !uuid(task) || raw.len() > 131072 || stamp <= 0 || index_count.is_some_and(|n| n != 2) {
            return Err(UNSUPPORTED);
        }
        let row = object(raw).ok_or(UNSUPPORTED)?;
        let checked = checked_record(raw, task, false)?.ok_or(UNSUPPORTED)?;
        let ws = row["workspace"]
            .as_str()
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 128
                    && s.trim() == *s
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b" ._-".contains(&b))
            })
            .ok_or(UNSUPPORTED)?;
        let principal = fingerprint(&row["principalFingerprint"]).ok_or(UNSUPPORTED)?;
        let events = row["events"]
            .as_array()
            .filter(|v| v.len() == 2)
            .ok_or(UNSUPPORTED)?;
        if scope.is_some_and(|s| s != ws)
            || row["version"].as_u64() != Some(3)
            || row["status"] != "validation_failed"
            || checked["status"] != "validation_failed"
            || row["state"] != "waiting"
            || row["validation"] != "failed"
            || row["completionKnown"] != false
            || row["currentStage"] != "Validation failed"
            || row["errorSummary"] != FAILURE
            || (!row["mode"].is_null() && row["mode"] != "normal")
            || !cold_overview::no_inline_goal(&row)
            || ["title", "objective"]
                .iter()
                .any(|k| row[*k].as_str().is_none_or(|s| s.trim().is_empty()))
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
            || ["calls", "toolCallCount"]
                .iter()
                .any(|k| row[*k].as_u64() != Some(2))
            || row["successfulToolCallCount"].as_u64() != Some(1)
            || ["committed", "pushed", "prDrafted", "changedFilesTruncated"]
                .iter()
                .any(|k| row[*k] != false)
            || [
                "endedAt",
                "completedAt",
                "cancelledAt",
                "inactiveAt",
                "endReason",
                "terminalReason",
                "completionSource",
                "cancellationInitiator",
                "resumeStatus",
                "backgroundOperation",
                "backgroundOperations",
                "commitHead",
                "commitHeads",
                "summary",
                "resultSummary",
            ]
            .iter()
            .any(|k| !none(&row[*k]))
            || (!row["terminal"].is_null() && row["terminal"] != false)
            || ["currentOperations", "changedFiles"]
                .iter()
                .any(|k| !row[*k].as_array().is_some_and(Vec::is_empty))
        {
            return Err(UNSUPPORTED);
        }
        let start = iso(db, &row["startedAtIso"])?;
        if row["startedAt"].as_i64() != Some(start)
            || iso(db, &row["createdAt"])? != start
            || row["durationMs"].as_u64().is_none_or(|x| x > 86_400_000)
        {
            return Err(UNSUPPORTED);
        }
        // Match the admitted project's real summary and parent principal on
        // the very same read as the goal markers and complete receipt index.
        let compare:bool=db.query_row(
          "SELECT EXISTS(SELECT 1 FROM task_history_summaries s WHERE s.id=?1
           AND s.workspace=?2 AND s.updated_at_ms=?3 AND s.status='validation_failed'
           AND CASE WHEN length(CAST(s.payload AS BLOB))<=131072 AND json_valid(s.payload) THEN
               json_extract(s.payload,'$.principalFingerprint')=?4 AND json_extract(s.payload,'$.workspace')=?2
               AND json_extract(s.payload,'$.id')=?1 AND json_extract(s.payload,'$.taskId')=?1
               AND json_extract(s.payload,'$.sessionId')=?1 END)
           AND NOT EXISTS(SELECT 1 FROM state_meta WHERE key IN (?5,?6))",
          params![task,ws,stamp,principal,format!("chatgpt_goal:{task}"),format!("chatgpt_goal_link:{task}")],
          |r|r.get(0)).map_err(|_|INACCESSIBLE)?;
        if !compare {
            return Err(UNSUPPORTED);
        }

        let mut last = iso(db, &row["updatedAt"])?;
        let last_activity = cold_overview::utc_ms(db, &row["lastActivityAt"])
            .filter(|n| *n >= start)
            .ok_or(UNSUPPORTED)?;
        last = last.max(last_activity);
        let workspace_generation = events[0]["taskWorkspaceGeneration"]
            .as_u64()
            .ok_or(UNSUPPORTED)?;
        let mut sql=db.prepare(
          "SELECT event_key,event_index,task_updated_at_ms,event_timestamp,workspace,session_id,
           CASE WHEN length(CAST(payload AS BLOB))<=32768 THEN payload END
           FROM task_history_events WHERE task_id=?1 ORDER BY event_index LIMIT 3"
        ).map_err(|_|INACCESSIBLE)?;
        let mut index = sql.query([task]).map_err(|_| INACCESSIBLE)?;
        let mut entries = Vec::with_capacity(2);
        let mut hints = Vec::with_capacity(2);
        let mut first_ts = None;
        let mut first_ids = None;
        let mut previous = start;
        for (position, e) in events.iter().enumerate() {
            let ok = position == 0;
            let id = uid(&e["eventId"])?;
            let audit = uid(&e["auditId"])?;
            let meta = &e["metadata"];
            let (kind, action, title, name, public_action) = if ok {
                (
                    "task.started",
                    "work.begin",
                    "Task started",
                    "relai_work",
                    "begin",
                )
            } else {
                (
                    "tool.call.completed",
                    "validate.checks",
                    "Validation failed",
                    "relai_validate",
                    "checks",
                )
            };
            let tool = json!({"name":name,"operation":title,"invocationId":id});
            let ms = iso(db, &e["timestamp"])?;
            if ms < previous
                || first_ids.is_some_and(|(v, a)| v == id || a == audit)
                || !canonical_event(e, task)
                || e["workspace"] != ws
                || e["operationId"] != id
                || e["sequence"].as_u64() != Some(position as u64 + 1)
                || e["category"] != "tool"
                || e["eventType"] != kind
                || e["action"] != action
                || e["title"] != title
                || e["operation"] != title
                || e["tool"] != tool
                || e["status"] != if ok { "succeeded" } else { "failed" }
                || e["ok"] != ok
                || e["target"] != json!({"type":"workspace"})
                || e["taskIdentityVersion"].as_u64() != Some(2)
                || e["duplicateRequest"] != false
                || [
                    "taskIdExplicit",
                    "taskHistoryEligible",
                    "taskResultFactsEligible",
                ]
                .iter()
                .any(|k| e[*k] != true)
                || e["taskWorkspaceGeneration"].as_u64() != Some(workspace_generation)
                || ["taskMutationGeneration", "taskValidatedMutationGeneration"]
                    .iter()
                    .any(|k| e[*k].as_u64() != Some(0))
                || ["taskOwnedChangedFiles", "externalChangedFiles"]
                    .iter()
                    .any(|k| !e[*k].as_array().is_some_and(Vec::is_empty))
                || [
                    "changedFiles",
                    "possibleChangedFiles",
                    "mutationEffect",
                    "mutationUnknown",
                    "completionKnown",
                    "endReason",
                    "completionSource",
                    "taskSummary",
                    "commitHead",
                    "commitCreated",
                    "pushPublished",
                ]
                .iter()
                .any(|k| !none(&e[*k]))
                || meta["internalOperation"] != action
                || meta["publicAction"] != public_action
                || ["changedFileCount", "pathCount"]
                    .iter()
                    .any(|k| meta[*k].as_u64() != Some(0))
                || ["filePaths", "changedFiles"]
                    .iter()
                    .any(|k| !none(&meta[*k]))
            {
                return Err(UNSUPPORTED);
            }
            previous = ms;
            if ok {
                first_ids = Some((id, audit));
                if !e["error"].is_null()
                    || !e["validationStatus"].is_null()
                    || e["result"] != json!({"outcome":"Completed successfully","warningCount":0})
                {
                    return Err(UNSUPPORTED);
                }
            } else if e["error"] != json!({"message":FAILURE,"retryable":false})
                || e["validationStatus"] != "failed"
                || fingerprint(&e["validationFingerprint"]).is_none()
                || e["result"] != json!({"outcome":"Validation failed","warningCount":0})
                || meta["validationStatus"] != "failed"
                || meta["resultStatus"] != "failed"
                || meta["cancelled"] != false
                || meta["checkCount"].as_u64() != Some(1)
                || meta["failedCount"].as_u64() != Some(1)
                || meta["passedCount"].as_u64() != Some(0)
                || meta["skippedCount"].as_u64() != Some(0)
            {
                return Err(UNSUPPORTED);
            }
            // Exactly the released storedSessionActivityMs clocks, not the
            // index update stamp or startedAt + a guessed duration.
            for k in ["completedAt", "timestamp", "ts", "startedAt"] {
                let at = iso(db, &e[k])?;
                if at < start {
                    return Err(UNSUPPORTED);
                }
                last = last.max(at);
            }
            let indexed = index.next().map_err(|_| INACCESSIBLE)?.ok_or(UNSUPPORTED)?;
            let key: String = indexed.get(0).map_err(|_| INACCESSIBLE)?;
            let pos: i64 = indexed.get(1).map_err(|_| INACCESSIBLE)?;
            let generation: i64 = indexed.get(2).map_err(|_| INACCESSIBLE)?;
            let timestamp: String = indexed.get(3).map_err(|_| INACCESSIBLE)?;
            let found_ws: String = indexed.get(4).map_err(|_| INACCESSIBLE)?;
            let found_id: String = indexed.get(5).map_err(|_| INACCESSIBLE)?;
            let raw_event: Option<String> = indexed.get(6).map_err(|_| INACCESSIBLE)?;
            let raw_event = raw_event.ok_or(UNSUPPORTED)?;
            if key != format!("id:{id}")
                || pos != position as i64
                || generation != stamp
                || e["timestamp"] != timestamp
                || found_ws != ws
                || found_id != task
                || object(&raw_event).as_ref() != Some(e)
            {
                return Err(UNSUPPORTED);
            }
            if ok {
                first_ts = Some(timestamp);
            }
            // Fixed labels only: no command, raw reason, run instructions,
            // lookup resource, file or evidence body in the response.
            let view = json!({"schemaVersion":3,"eventId":id,"operationId":id,"taskId":task,"sessionId":task,"workspace":ws,
                "sequence":position+1,"timestamp":e["timestamp"],"category":"tool","action":action,
                "title":title,"operation":title,"status":e["status"],"ok":ok,"tool":tool,
                "metadata":if ok {json!({})}else{json!({"validationStatus":"failed"})}});
            hints.push(EventOrder::from_row(&raw_event, &view));
            entries.push(view);
        }
        if index.next().map_err(|_| INACCESSIBLE)?.is_some() {
            return Err(UNSUPPORTED);
        }
        let inactive = last
            .checked_add(IDLE_MS)
            .filter(|n| *n <= now)
            .ok_or(UNSUPPORTED)?;
        let iso: String = db
            .query_row(
                "SELECT strftime('%Y-%m-%dT%H:%M:%fZ',?1/1000.0,'unixepoch')",
                [inactive],
                |r| r.get(0),
            )
            .map_err(|_| INACCESSIBLE)?;
        let public = json!({"id":task,"taskId":task,"sessionId":task,"workspace":ws,
            "title":checked["title"],"objective":checked["objective"],"status":"inactive","state":"inactive",
            "resumeStatus":"validation_failed","validation":"failed","completionKnown":false,
            "inactiveAt":iso,"updatedAt":iso,"lastActivityAt":last,"startedAt":row["startedAt"],
            "startedAtIso":row["startedAtIso"],"createdAt":row["createdAt"],"durationMs":row["durationMs"],
            "endedAt":null,"completedAt":null,"cancelledAt":null,"endReason":"","currentStage":"Inactive",
            "currentActivity":"Checks failed","operation":"Validation failed","activeCalls":0,"currentOperations":[],
            "calls":2,"toolCallCount":2,"successfulToolCallCount":1,"failedToolCallCount":0,"failures":0,
            "changedFileCount":0,"productChangedFileCount":0,"supportArtifactCount":0});
        let cursor = json!({"eventTimestamp":first_ts.ok_or(UNSUPPORTED)?,"taskUpdatedAtMs":stamp,"taskId":task,"eventIndex":0});
        Ok(Self {
            public,
            entries,
            hints,
            cursor,
        })
    }

    pub(super) fn summary(self) -> Value {
        self.public
    }

    fn reply(self, activity_only: bool) -> HistoryReply {
        let Self {
            mut public,
            mut entries,
            mut hints,
            cursor,
        } = self;
        let page = json!({"hasMore":false,"nextCursor":cursor,"totalCount":2});
        if activity_only {
            // The stock selected activity-only page is latest-first including
            // tie-breaking by index. Keep embedded full Details oldest-first.
            entries.reverse();
            hints.reverse();
            HistoryReply::selected(
                json!({"ok":true,"activity":{"entries":entries,"page":page}}),
                WireScope::Activity,
                hints,
            )
        } else {
            public["events"] = json!(entries);
            HistoryReply::selected(
                json!({"ok":true,"session":public,"activity":page}),
                WireScope::Detail,
                hints,
            )
        }
    }
}

pub(super) fn selected(
    db: &Connection,
    task: &str,
    activity_only: bool,
    now: i64,
) -> Result<Option<HistoryReply>> {
    if !uuid(task) {
        return Ok(None);
    }
    let found: Option<(i64, String)> = db
        .query_row(
            "SELECT updated_at_ms,payload FROM task_history WHERE id=?1 AND
         CASE WHEN length(CAST(payload AS BLOB))<=131072 AND json_valid(payload)
          THEN json_extract(payload,'$.status')='validation_failed' END",
            [task],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|_| INACCESSIBLE)?;
    found
        .map(|(stamp, raw)| {
            Projection::admit(db, &raw, task, None, stamp, None, now)
                .map(|v| v.reply(activity_only))
        })
        .transpose()
}
