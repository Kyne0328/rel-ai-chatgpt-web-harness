//! One ordinary completed task's bounded selected activity page. No audit
//! trace, task or credential grant, filesystem work or data-source authority.
use super::{
    INACCESSIBLE, Result, UNSUPPORTED, canonical_event, cold_overview, object,
    retained_activity_display,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::HashSet;

const MAX_EVENTS: usize = 32;
const MAX_ROW: usize = 256 * 1024;
const MAX_FILES: usize = 16;
type Cursor = (String, i64, String, i64);

pub(super) struct Projection {
    workspace: String,
    events: Vec<Entry>, // indexed by the exact embedded position
}
struct Entry {
    event_time: String,
    stamp: i64,
    id: String,
    public: Value,
}

fn nothing(v: &Value) -> bool {
    v.is_null() || v == "" || v.as_array().is_some_and(Vec::is_empty)
}

fn label(v: &Value, space: bool) -> Option<&str> {
    v.as_str().filter(|s| {
        !s.is_empty()
            && s.len() <= 128
            && s.trim() == *s
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b) || (space && b == b' '))
    })
}

fn uuid(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| {
        s.len() == 36
            && s.bytes().enumerate().all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
                }
            })
    })
}

fn safe_path(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 240
        && s.split('/').all(|part| {
            !part.is_empty()
                && !matches!(part, "." | "..")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
}

/// This discriminator selects additional verification; never grants anything.
pub(super) fn indicated(raw: &str) -> bool {
    object(raw).is_some_and(|r| {
        r["status"] == "completed"
            && r["events"].as_array().is_some_and(|events| {
                events.iter().any(|e| {
                    e["eventType"] == "tool.call.completed"
                        && ((e["action"] == "read"
                            && e["metadata"]["pathCount"].as_u64().is_some_and(|n| n > 1))
                            || matches!(e["action"].as_str(), Some("snapshot" | "work.plan")))
                })
            })
    })
}

impl Projection {
    pub(super) fn admit(
        read: &Connection,
        raw: &str,
        task: &str,
        expected_workspace: Option<&str>,
    ) -> Result<Self> {
        if raw.len() > MAX_ROW {
            return Err(UNSUPPORTED);
        }
        let row = object(raw).ok_or(UNSUPPORTED)?;
        let workspace = label(&row["workspace"], true).ok_or(UNSUPPORTED)?;
        let principal = row["principalFingerprint"]
            .as_str()
            .filter(|s| {
                s.len() == 43
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
            })
            .ok_or(UNSUPPORTED)?;
        let embedded = row["events"].as_array().ok_or(UNSUPPORTED)?;
        let all = embedded.len();
        if label(&row["id"], false) != Some(task)
            || row["taskId"] != task
            || row["sessionId"] != task
            || expected_workspace.is_some_and(|w| w != workspace)
            || row["version"].as_u64() != Some(3)
            || row["status"] != "completed"
            || row["state"] != "ended"
            || row["completionKnown"] != true
            || row["endReason"] != "explicit_completion"
            || row["validation"] != "not_required"
            || (!row["mode"].is_null() && row["mode"] != "normal")
            || !cold_overview::no_inline_goal(&row)
            || !(3..=MAX_EVENTS).contains(&all)
            || [
                "activeCalls",
                "changedFileCount",
                "failedToolCallCount",
                "failures",
            ]
            .iter()
            .any(|k| row[*k].as_u64() != Some(0))
            || ["toolCallCount", "successfulToolCallCount", "calls"]
                .iter()
                .any(|k| row[*k].as_u64() != Some(all as u64))
            || !row["currentOperations"]
                .as_array()
                .is_some_and(Vec::is_empty)
            || !row["changedFiles"].as_array().is_some_and(Vec::is_empty)
            || ["changedFilesTruncated", "committed", "pushed", "prDrafted"]
                .iter()
                .any(|k| row[*k] != false)
            || [
                "backgroundOperation",
                "backgroundOperations",
                "commitHead",
                "commitHeads",
                "cancelledAt",
                "cancellationInitiator",
            ]
            .iter()
            .any(|k| !nothing(&row[*k]))
        {
            return Err(UNSUPPORTED);
        }
        let completed = cold_overview::utc_ms(read, &row["completedAt"]).ok_or(UNSUPPORTED)?;
        if completed == 0 || cold_overview::utc_ms(read, &row["endedAt"]) != Some(completed) {
            return Err(UNSUPPORTED);
        }
        // Same owner and project in the exact selected full and summary rows;
        // the fingerprint is neither borrowed from a query nor returned.
        let stamp: Option<i64> = read.query_row(
            "SELECT h.updated_at_ms FROM task_history h
             JOIN task_history_summaries s ON s.id=h.id AND s.updated_at_ms=h.updated_at_ms
             WHERE h.id=?1 AND h.updated_at_ms>0 AND s.workspace=?2 AND s.status='completed'
              AND CASE WHEN length(CAST(s.payload AS BLOB))<=262144 AND json_valid(s.payload)
               THEN json_extract(s.payload,'$.principalFingerprint')=?3
                AND json_extract(s.payload,'$.id')=?1 AND json_extract(s.payload,'$.taskId')=?1
                AND json_extract(s.payload,'$.sessionId')=?1 AND json_extract(s.payload,'$.workspace')=?2 END
              AND NOT EXISTS(SELECT 1 FROM state_meta WHERE key IN (?4,?5))",
            params![task,workspace,principal,format!("chatgpt_goal:{task}"),format!("chatgpt_goal_link:{task}")],
            |r| r.get(0)).optional().map_err(|_| INACCESSIBLE)?;
        let stamp = stamp.ok_or(UNSUPPORTED)?;
        let mut stmt = read.prepare(
            "SELECT event_key,event_index,task_updated_at_ms,event_timestamp,workspace,session_id,
             CASE WHEN length(CAST(payload AS BLOB))<=32768 THEN payload END
             FROM task_history_events WHERE task_id=?1 ORDER BY event_index LIMIT ?2"
        ).map_err(|_| INACCESSIBLE)?;
        let mut index = stmt
            .query(params![task, MAX_EVENTS as i64 + 1])
            .map_err(|_| INACCESSIBLE)?;
        let mut receipts = Vec::with_capacity(all);
        let mut event_ids = HashSet::new();
        let mut audit_ids = HashSet::new();
        let mut last_time = 0;
        for (position, event) in embedded.iter().enumerate() {
            let id = uuid(&event["eventId"]).ok_or(UNSUPPORTED)?;
            let audit_id = uuid(&event["auditId"]).ok_or(UNSUPPORTED)?;
            let event_time = event["timestamp"].as_str().ok_or(UNSUPPORTED)?;
            let event_ms = cold_overview::utc_ms(read, &event["timestamp"]).ok_or(UNSUPPORTED)?;
            if !canonical_event(event, task)
                || event["workspace"] != workspace
                || event["sequence"].as_u64() != Some(position as u64 + 1)
                || event_ms == 0
                || event_ms < last_time
                || cold_overview::utc_ms(read, &event["ts"]).ok_or(UNSUPPORTED)? == 0
                || !event_ids.insert(id)
                || !audit_ids.insert(audit_id)
            {
                return Err(UNSUPPORTED);
            }
            last_time = event_ms;
            let action = event["action"].as_str().ok_or(UNSUPPORTED)?;
            if (position == 0 && action != "work.begin")
                || (position + 1 == all && !matches!(action, "work.finish" | "finish"))
                || (position > 0
                    && position + 1 < all
                    && !matches!(action, "work.plan" | "snapshot" | "read"))
            {
                return Err(UNSUPPORTED);
            }
            let item = index.next().map_err(|_| INACCESSIBLE)?.ok_or(UNSUPPORTED)?;
            let key: String = item.get(0).map_err(|_| INACCESSIBLE)?;
            let i: i64 = item.get(1).map_err(|_| INACCESSIBLE)?;
            let stored_stamp: i64 = item.get(2).map_err(|_| INACCESSIBLE)?;
            let stored_time: String = item.get(3).map_err(|_| INACCESSIBLE)?;
            let w: String = item.get(4).map_err(|_| INACCESSIBLE)?;
            let id_session: String = item.get(5).map_err(|_| INACCESSIBLE)?;
            let entry: Option<String> = item.get(6).map_err(|_| INACCESSIBLE)?;
            if key != format!("id:{id}")
                || i != position as i64
                || stored_stamp != stamp
                || stored_time != event_time
                || w != workspace
                || id_session != task
                || object(entry.as_deref().ok_or(UNSUPPORTED)?).as_ref() != Some(event)
            {
                return Err(UNSUPPORTED);
            }
            receipts.push(Entry {
                event_time: stored_time,
                stamp,
                id: id.to_owned(),
                public: project(event, id, action)?,
            });
        }
        if index.next().map_err(|_| INACCESSIBLE)?.is_some() {
            return Err(UNSUPPORTED);
        }
        Ok(Self {
            workspace: workspace.to_owned(),
            events: receipts,
        })
    }

    pub(super) fn workspace(&self) -> &str {
        &self.workspace
    }

    pub(super) fn check_cursor(&self, cursor: Option<&Cursor>, task: &str) -> Result<()> {
        if let Some((ts, stamp, id, index)) = cursor {
            let entry = usize::try_from(*index)
                .ok()
                .and_then(|i| self.events.get(i))
                .ok_or(UNSUPPORTED)?;
            if &entry.event_time != ts || entry.stamp != *stamp || id != task {
                return Err(UNSUPPORTED);
            }
        }
        Ok(())
    }

    pub(super) fn indexed(&self, index: i64, event: &Value) -> Result<Value> {
        let entry = usize::try_from(index)
            .ok()
            .and_then(|i| self.events.get(i))
            .ok_or(UNSUPPORTED)?;
        if event["eventId"] != entry.id {
            return Err(UNSUPPORTED);
        }
        Ok(entry.public.clone())
    }
}

fn project(event: &Value, id: &str, action: &str) -> Result<Value> {
    let (kind, internal, name, public_action) = match action {
        "work.begin" => ("task.started", "work.begin", "relai_work", Some("begin")),
        "work.plan" => (
            "tool.call.completed",
            "work.plan",
            "relai_work",
            Some("plan"),
        ),
        "snapshot" => ("tool.call.completed", "snapshot", "relai_snapshot", None),
        "read" => ("tool.call.completed", "read", "relai_read", None),
        "work.finish" | "finish" => (
            "task.completion.committed",
            "work.finish",
            "relai_work",
            Some("finish"),
        ),
        _ => return Err(UNSUPPORTED),
    };
    let metadata = &event["metadata"];
    let finish = internal == "work.finish";
    if event["category"] != "tool"
        || event["eventType"] != kind
        || event["status"] != "succeeded"
        || event["ok"] != true
        || event["operationId"] != id
        || event["taskIdentityVersion"].as_u64() != Some(2)
        || [
            "taskIdExplicit",
            "taskHistoryEligible",
            "taskResultFactsEligible",
        ]
        .iter()
        .any(|k| event[*k] != true)
        || event["duplicateRequest"] != false
        || metadata["internalOperation"] != internal
        || metadata["publicAction"].as_str() != public_action
        || (public_action.is_none() && !metadata["publicAction"].is_null())
        || metadata["changedFileCount"].as_u64() != Some(0)
        || [
            "changedFiles",
            "taskOwnedChangedFiles",
            "externalChangedFiles",
            "possibleChangedFiles",
        ]
        .iter()
        .any(|k| !nothing(&event[*k]))
        || [
            "taskMutationGeneration",
            "taskWorkspaceGeneration",
            "taskValidatedMutationGeneration",
        ]
        .iter()
        .any(|k| event[*k].as_u64() != Some(0))
        || [
            "mutationEffect",
            "mutationUnknown",
            "error",
            "validationFingerprint",
            "commitHead",
            "commitCreated",
            "pushPublished",
        ]
        .iter()
        .any(|k| !event[*k].is_null())
        || (finish
            && (event["completionKnown"] != true
                || event["endReason"] != "explicit_completion"
                || event["completionSource"] != "relai_work:finish"
                || event["validationStatus"] != "not_required"))
        || (!finish
            && [
                "completionKnown",
                "endReason",
                "completionSource",
                "taskSummary",
                "validationStatus",
            ]
            .iter()
            .any(|k| !event[*k].is_null()))
    {
        return Err(UNSUPPORTED);
    }
    let mut public_meta = json!({});
    let (title, outcome, affected) = if action == "read" {
        let from = metadata["filePaths"].as_array().ok_or(UNSUPPORTED)?;
        let n = from.len();
        if !(1..=MAX_FILES).contains(&n) || metadata["pathCount"].as_u64() != Some(n as u64) {
            return Err(UNSUPPORTED);
        }
        let paths: Vec<_> = from
            .iter()
            .map(|v| v.as_str().filter(|p| safe_path(p)))
            .collect::<Option<_>>()
            .ok_or(UNSUPPORTED)?;
        let unique: HashSet<_> = paths.iter().collect();
        let path = paths[0];
        if unique.len() != n
            || event["target"]
                != json!({"type":"file","displayName":path,"workspaceRelativePath":path})
        {
            return Err(UNSUPPORTED);
        }
        let title = if n == 1 {
            "Read 1 file".to_owned()
        } else {
            format!("Read {n} files")
        };
        public_meta = json!({"filePaths":paths,"pathCount":n});
        (title.clone(), title, Some(n))
    } else {
        if event["target"] != json!({"type":"workspace"})
            || metadata["pathCount"].as_u64() != Some(0)
            || !nothing(&metadata["filePaths"])
        {
            return Err(UNSUPPORTED);
        }
        let (title, outcome) = match action {
            "work.begin" => ("Task started", "Completed successfully"),
            "work.plan" => ("Task plan updated", "Completed successfully"),
            "snapshot" => ("Repository overview", "Repository overview"),
            _ => ("Task completed", "Completed successfully"),
        };
        (title.to_owned(), outcome.to_owned(), None)
    };
    let mut result = json!({"outcome":outcome,"warningCount":0});
    if let Some(count) = affected {
        result["affectedItemCount"] = json!(count);
    }
    let tracker = json!({"name":name,"operation":title,"invocationId":id});
    let compact_finish = action == "finish" && event["tool"] == "work.finish";
    if event["title"] != title
        || event["operation"] != title
        || event["result"] != result
        || (!compact_finish && (event["tool"] != tracker || action == "finish"))
    {
        return Err(UNSUPPORTED);
    }
    // No unrestricted summary/metadata, raw audit IDs, output or file access.
    let mut public = json!({"schemaVersion":3,"eventId":id,"operationId":id,
        "taskId":event["taskId"],"sessionId":event["sessionId"],"workspace":event["workspace"],
        "sequence":event["sequence"],"timestamp":event["timestamp"],"category":"tool",
        "action":action,"status":"succeeded","title":title,"operation":title,"ok":true,
        "tool":if compact_finish { json!("work.finish") } else { tracker },
        "target":event["target"],"result":result,"metadata":public_meta});
    if action == "snapshot" {
        public["summary"] = json!("Inspected repository overview.");
    }
    for k in ["durationMs", "ms", "startedAt", "completedAt", "ts"] {
        if let Some(v) = event.get(k) {
            if !v.is_null() {
                public[k] = v.clone();
            }
        }
    }
    retained_activity_display::clean(public)
}
