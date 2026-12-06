//! Existing saved Details for bounded tagged ordinary completed handoffs.
//! Only already recorded facts. No file path/body, validation run or audit.
use super::{
    EventOrder, HistoryReply, INACCESSIBLE, Result, UNSUPPORTED, WireScope, canonical_event,
    checked_record, cold_overview, object, public_session,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::HashSet;

// Stock records this closed check failure twice: the task's historical
// errorSummary and the exact failed validation observation. Neither raw
// field belongs to the bounded public handoff projection.
const RECORDED_CHECK_FAILURE: &str = "relai_validate returned ok:false";

fn uid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
            }
        })
}
fn identity(v: &Value) -> Result<&str> {
    v.as_str().filter(|s| uid(s)).ok_or(UNSUPPORTED)
}
fn none(v: &Value) -> bool {
    v.is_null() || v == "" || v.as_array().is_some_and(Vec::is_empty)
}
fn iso(db: &Connection, v: &Value) -> Result<i64> {
    v.as_str().filter(|s| s.len() == 24).ok_or(UNSUPPORTED)?;
    cold_overview::utc_ms(db, v)
        .filter(|n| *n > 0)
        .ok_or(UNSUPPORTED)
}
fn document(v: &Value) -> Option<&str> {
    let s = v.as_str()?;
    (s.len() <= 128
        && !s.starts_with('.')
        && s.ends_with(".md")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)))
    .then_some(s)
}

// Additional exact stock branch: a plain source file was edited, and the
// already recorded successful validation atomically closed this same task.
// This relative name is validated only as data for the receipt join.
fn edited_source(v: &Value) -> Option<&str> {
    let full = v.as_str()?;
    let leaf = full.strip_prefix("src/")?;
    let stem = leaf.strip_suffix(".js")?;
    (!stem.is_empty()
        && stem.len() <= 100
        && stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)))
    .then_some(full)
}

// Grouped delivery uses exact ordinary relative names only inside the
// recorded receipt comparison; nothing resolves or exports any path.
fn project_file(v: &Value) -> Option<&str> {
    let path = v.as_str()?;
    (!path.is_empty()
        && path.len() <= 240
        && path.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
        && !super::SUPPORT.is_match(path))
    .then_some(path)
}

fn proves_pass(
    db: &Connection,
    row: &Value,
    event: &Value,
    file: &Value,
    workspace_generation: u64,
    start: i64,
    end: i64,
) -> Result<()> {
    let fp = event["validationFingerprint"]
        .as_str()
        .filter(|s| {
            s.len() == 43
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        })
        .ok_or(UNSUPPORTED)?;
    // Stock retains an observation and the exact scoped evidence for this
    // one check. Match both typed receipts; never use paths or check
    // arguments to ask the current workspace about freshness.
    let receipts = row["workflowEvidence"]
        .as_array()
        .filter(|v| v.len() == 2)
        .ok_or(UNSUPPORTED)?;
    let mut observed = 0;
    let mut scoped = 0;
    for receipt in receipts {
        let at = iso(db, &receipt["createdAt"])?;
        if receipt["version"].as_u64() != Some(1)
            || receipt["kind"] != "check"
            || receipt["sourceTool"] != "validate.checks"
            || receipt["outcome"] != "passed"
            || receipt["repositoryFingerprint"] != fp
            || receipt["mutationGeneration"].as_u64() != Some(1)
            || receipt["workspaceGeneration"].as_u64() != Some(workspace_generation)
            || at < start
            || at > end
        {
            return Err(UNSUPPORTED);
        }
        if receipt["paths"].as_array().is_some_and(Vec::is_empty) {
            observed += 1;
        } else if &receipt["paths"] == file {
            scoped += 1;
        } else {
            return Err(UNSUPPORTED);
        }
    }
    if observed != 1 || scoped != 1 {
        return Err(UNSUPPORTED);
    }
    Ok(())
}

pub(super) fn get(db: &Connection, task: &str) -> Result<Option<HistoryReply>> {
    if !uid(task) {
        return Ok(None);
    }
    let found:Option<(i64,String)>=db.query_row(
        "SELECT updated_at_ms,payload FROM task_history WHERE id=?1
         AND CASE WHEN length(CAST(payload AS BLOB))<=131072 AND json_valid(payload) THEN
           json_extract(payload,'$.status')='completed' AND (
           (json_extract(payload,'$.changedFileCount')=1
           AND (json_extract(payload,'$.validation') IN ('not_run','failed') OR (
            json_extract(payload,'$.validation')='passed'
            AND json_type(payload,'$.events')='array' AND json_array_length(payload,'$.events')=3
            AND json_extract(payload,'$.events[2].completionSource')='relai_validate:checks'
            AND json_type(payload,'$.changedFiles')='array' AND json_array_length(payload,'$.changedFiles')=1
            AND json_type(payload,'$.changedFiles[0]')='text'
            AND substr(json_extract(payload,'$.changedFiles[0]'),1,4)='src/'
            AND substr(json_extract(payload,'$.changedFiles[0]'),-3)='.js'
            AND length(json_extract(payload,'$.changedFiles[0]')) BETWEEN 8 AND 107
            AND instr(json_extract(payload,'$.changedFiles[0]'),char(0))=0
            AND substr(json_extract(payload,'$.changedFiles[0]'),5,
                    length(json_extract(payload,'$.changedFiles[0]'))-7) NOT GLOB '*[^A-Za-z0-9_-]*'
           ))) OR (
            json_extract(payload,'$.validation')='passed'
            AND json_type(payload,'$.events')='array' AND json_array_length(payload,'$.events')=4
            AND json_extract(payload,'$.events[0].action')='work.begin'
            AND json_extract(payload,'$.events[1].action')='edit'
            AND json_extract(payload,'$.events[2].action')='validate.checks'
            AND json_extract(payload,'$.events[3].completionSource')='relai_work:finish'
            AND json_type(payload,'$.changedFiles')='array'
            AND json_array_length(payload,'$.changedFiles') BETWEEN 2 AND 8
            AND json_extract(payload,'$.changedFileCount')=json_array_length(payload,'$.changedFiles')
            AND json_extract(payload,'$.productChangedFileCount')=json_extract(payload,'$.changedFileCount')
            AND json_extract(payload,'$.supportArtifactCount')=0
            AND (SELECT count(DISTINCT p.value) FROM json_each(payload,'$.changedFiles') AS p)
                =json_array_length(payload,'$.changedFiles')
            AND NOT EXISTS (SELECT 1 FROM json_each(payload,'$.changedFiles') AS p
             WHERE p.type!='text' OR length(p.value) NOT BETWEEN 1 AND 240
             OR p.value GLOB '*[^A-Za-z0-9_./-]*' OR instr(p.value,char(0))!=0
             OR p.value GLOB '/*' OR p.value GLOB '*/' OR p.value GLOB '*//*'
             OR p.value GLOB '.*' OR p.value GLOB '*/.*')
           )) END",
        [task],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(|_|INACCESSIBLE)?;
    let Some((stamp, raw)) = found else {
        return Ok(None);
    };
    let row = object(&raw).ok_or(UNSUPPORTED)?;
    let events = row["events"].as_array().ok_or(UNSUPPORTED)?;
    let passed = row["validation"] == "passed";
    // SQL has already restricted both forms; proofs below still validate
    // each recognized receipt and reject malformed variants.
    let atomic = passed && events.len() == 3;
    let grouped = passed && events.len() == 4;
    if atomic
        && !row["changedFiles"]
            .as_array()
            .is_some_and(|v| v.len() == 1 && edited_source(&v[0]).is_some())
    {
        return Err(UNSUPPORTED);
    }
    if grouped
        && !row["changedFiles"].as_array().is_some_and(|v| {
            (2..=8).contains(&v.len())
                && v.iter()
                    .map(project_file)
                    .collect::<Option<HashSet<_>>>()
                    .is_some_and(|paths| paths.len() == v.len())
        })
    {
        // A different support/path-profile is not this additional family.
        // Leave its original generic selected handling exactly as before.
        return Ok(None);
    }
    if !events.iter().any(|e| {
        e["eventType"] == "tool.call.completed"
            && e["action"] == "edit"
            && e["tool"]["name"] == "relai_edit"
    }) {
        return if passed { Err(UNSUPPORTED) } else { Ok(None) };
    }
    let checked = checked_record(&raw, task, false)?.ok_or(UNSUPPORTED)?;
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
    let owner = row["principalFingerprint"]
        .as_str()
        .filter(|s| {
            s.len() == 43
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        })
        .ok_or(UNSUPPORTED)?;
    let validation = row["validation"]
        .as_str()
        .filter(|s| matches!(*s, "not_run" | "failed" | "passed"))
        .ok_or(UNSUPPORTED)?;
    let failed = validation == "failed";
    let count = if failed || grouped { 4 } else { 3 };
    let owned = row["changedFiles"]
        .as_array()
        .filter(|v| {
            if grouped {
                (2..=8).contains(&v.len())
            } else {
                v.len() == 1
            }
        })
        .ok_or(UNSUPPORTED)?;
    let leaf = if atomic {
        edited_source(&owned[0])
    } else if grouped {
        project_file(&owned[0])
    } else {
        document(&owned[0])
    }
    .ok_or(UNSUPPORTED)?;
    let file_count = owned.len() as u64;
    let title_edit = if grouped {
        format!("Updated {file_count} files")
    } else {
        "Updated 1 file".to_owned()
    };
    let summary = row["summary"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 8_000)
        .ok_or(UNSUPPORTED)?;
    if stamp <= 0
        || row["version"].as_u64() != Some(3)
        || checked["status"] != "completed"
        || row["state"] != "ended"
        || row["completionKnown"] != true
        || row["endReason"] != "explicit_completion"
        || row["resultSummary"] != summary
        || events.len() != count
        || !cold_overview::no_inline_goal(&row)
        || (!row["mode"].is_null() && row["mode"] != "normal")
        || ["title", "objective"]
            .iter()
            .any(|k| row[*k].as_str().is_none_or(|s| s.trim().is_empty()))
        || [
            "activeCalls",
            "failedToolCallCount",
            "failures",
            "supportArtifactCount",
        ]
        .iter()
        .any(|k| row[*k].as_u64() != Some(0))
        || ["changedFileCount", "productChangedFileCount"]
            .iter()
            .any(|k| row[*k].as_u64() != Some(file_count))
        || ["calls", "toolCallCount"]
            .iter()
            .any(|k| row[*k].as_u64() != Some(count as u64))
        || row["successfulToolCallCount"].as_u64() != Some(if grouped { 4 } else { 3 })
        || ["committed", "pushed", "prDrafted", "changedFilesTruncated"]
            .iter()
            .any(|k| row[*k] != false)
        || [
            "commitHead",
            "commitHeads",
            "backgroundOperation",
            "backgroundOperations",
            "cancellationInitiator",
        ]
        .iter()
        .any(|k| !none(&row[*k]))
        || if failed {
            row["errorSummary"] != RECORDED_CHECK_FAILURE
        } else {
            !none(&row["errorSummary"])
        }
        || !row["cancelledAt"].is_null()
        || !row["currentOperations"]
            .as_array()
            .is_some_and(Vec::is_empty)
    {
        return Err(UNSUPPORTED);
    }
    let start = iso(db, &row["startedAtIso"])?;
    let end = iso(db, &row["completedAt"])?;
    if row["startedAt"].as_i64() != Some(start)
        || iso(db, &row["createdAt"])? != start
        || ["endedAt", "lastActivityAt", "updatedAt"]
            .iter()
            .any(|k| row[*k] != row["completedAt"])
        || end < start
        || end - start > 86_400_000
        || row["durationMs"].as_i64() != Some(end - start)
    {
        return Err(UNSUPPORTED);
    }
    let same:bool=db.query_row(
         "SELECT EXISTS(SELECT 1 FROM task_history_summaries s WHERE s.id=?1 AND s.workspace=?2
          AND s.updated_at_ms=?3 AND s.status='completed'
          AND CASE WHEN length(CAST(s.payload AS BLOB))<=131072 AND json_valid(s.payload) THEN
            json_extract(s.payload,'$.principalFingerprint')=?4 AND json_extract(s.payload,'$.workspace')=?2
            AND json_extract(s.payload,'$.id')=?1 AND json_extract(s.payload,'$.taskId')=?1
            AND json_extract(s.payload,'$.sessionId')=?1 END)
          AND NOT EXISTS(SELECT 1 FROM state_meta WHERE key IN (?5,?6))",
         params![task,ws,stamp,owner,format!("chatgpt_goal:{task}"),format!("chatgpt_goal_link:{task}")],
         |r|r.get(0)).map_err(|_|INACCESSIBLE)?;
    if !same {
        return Err(UNSUPPORTED);
    }
    let base_generation = events[0]["taskWorkspaceGeneration"]
        .as_u64()
        .ok_or(UNSUPPORTED)?;
    let changed_generation = base_generation.checked_add(1).ok_or(UNSUPPORTED)?;
    let file = Value::Array(owned.clone());
    let target = json!({"type":"file","displayName":leaf,"workspaceRelativePath":leaf});
    let result = json!({"outcome":title_edit,"affectedItemCount":file_count,"warningCount":0});
    let mut statement = db
        .prepare(
            "SELECT event_key,event_index,task_updated_at_ms,event_timestamp,workspace,session_id,
         CASE WHEN length(CAST(payload AS BLOB))<=32768 THEN payload END
         FROM task_history_events WHERE task_id=?1 ORDER BY event_index LIMIT 5",
        )
        .map_err(|_| INACCESSIBLE)?;
    let mut indexed = statement.query([task]).map_err(|_| INACCESSIBLE)?;
    let (mut ids, mut audit_ids) = (HashSet::new(), HashSet::new());
    let (mut visible, mut hints) = (Vec::with_capacity(count), Vec::with_capacity(count));
    let mut cursor_time = String::new();
    let mut last = start;
    for (i, event) in events.iter().enumerate() {
        let id = identity(&event["eventId"])?;
        let audit_id = identity(&event["auditId"])?;
        let ms = iso(db, &event["timestamp"])?;
        let ts = iso(db, &event["ts"])?;
        let finished = i + 1 == count;
        let checking = failed && i == 2;
        let initial = i == 0;
        if ms < last
            || ms > end
            || ts < start
            || ts > end
            || !ids.insert(id)
            || !audit_ids.insert(audit_id)
            || !canonical_event(event, task)
            || event["workspace"] != ws
            || event["operationId"] != id
            || event["category"] != "tool"
            || event["sequence"].as_u64() != Some(i as u64 + 1)
            || event["taskIdentityVersion"].as_u64() != Some(2)
            || [
                "taskIdExplicit",
                "taskHistoryEligible",
                "taskResultFactsEligible",
            ]
            .iter()
            .any(|k| event[*k] != true)
            || event["duplicateRequest"] != false
            || event["status"] != if checking { "failed" } else { "succeeded" }
            || event["ok"] != !checking
            || !event["externalChangedFiles"]
                .as_array()
                .is_some_and(Vec::is_empty)
            || event["taskMutationGeneration"].as_u64() != Some(u64::from(!initial))
            || event["taskWorkspaceGeneration"].as_u64()
                != Some(if initial {
                    base_generation
                } else {
                    changed_generation
                })
            || event["taskValidatedMutationGeneration"].as_u64()
                != Some(u64::from((atomic && finished) || (grouped && i >= 2)))
            || (!initial && event["taskOwnedChangedFiles"] != file)
            || (!initial && (event["target"] != target || event["result"] != result))
            || (!finished
                && [
                    "completionKnown",
                    "endReason",
                    "completionSource",
                    "taskSummary",
                ]
                .iter()
                .any(|k| !event[*k].is_null()))
            || (!checking && !event["error"].is_null())
            || [
                "commitHead",
                "commitCreated",
                "pushPublished",
                "mutationUnknown",
                "possibleChangedFiles",
            ]
            .iter()
            .any(|k| !none(&event[*k]))
        {
            return Err(UNSUPPORTED);
        }
        last = ms;
        let record = indexed
            .next()
            .map_err(|_| INACCESSIBLE)?
            .ok_or(UNSUPPORTED)?;
        let index_key: String = record.get(0).map_err(|_| INACCESSIBLE)?;
        let position: i64 = record.get(1).map_err(|_| INACCESSIBLE)?;
        let generation: i64 = record.get(2).map_err(|_| INACCESSIBLE)?;
        let date: String = record.get(3).map_err(|_| INACCESSIBLE)?;
        let indexed_ws: String = record.get(4).map_err(|_| INACCESSIBLE)?;
        let indexed_task: String = record.get(5).map_err(|_| INACCESSIBLE)?;
        let payload: Option<String> = record.get(6).map_err(|_| INACCESSIBLE)?;
        let raw_event = payload.ok_or(UNSUPPORTED)?;
        if index_key != format!("id:{id}")
            || position != i as i64
            || generation != stamp
            || event["timestamp"] != date
            || indexed_ws != ws
            || indexed_task != task
            || object(&raw_event).as_ref() != Some(event)
        {
            return Err(UNSUPPORTED);
        }
        let meta = &event["metadata"];
        let show = if initial {
            cursor_time = date;
            if event["eventType"] != "task.started"
                || event["action"] != "work.begin"
                || !none(&event["validationStatus"])
                || !none(&event["mutationEffect"])
            {
                return Err(UNSUPPORTED);
            }
            let tool = json!({"name":"relai_work","operation":"Task started","invocationId":id});
            if event["tool"] != tool
                || event["title"] != "Task started"
                || event["operation"] != "Task started"
                || event["target"] != json!({"type":"workspace"})
                || event["result"] != json!({"outcome":"Completed successfully","warningCount":0})
                || !event["taskOwnedChangedFiles"]
                    .as_array()
                    .is_some_and(Vec::is_empty)
                || !none(&event["changedFiles"])
                || meta["internalOperation"] != "work.begin"
                || meta["publicAction"] != "begin"
                || meta["pathCount"].as_u64() != Some(0)
                || meta["changedFileCount"].as_u64() != Some(0)
            {
                return Err(UNSUPPORTED);
            }
            json!({"schemaVersion":3,"eventId":id,"operationId":id,"taskId":task,"sessionId":task,
                "workspace":ws,"sequence":1,"timestamp":event["timestamp"],"category":"tool","action":"work.begin",
                "status":"succeeded","ok":true,"title":"Task started","operation":"Task started","tool":tool,"metadata":{}})
        } else {
            let (action, title, tool, metadata) = if i == 1 {
                let tool = json!({"name":"relai_edit","operation":title_edit,"invocationId":id});
                if event["eventType"] != "tool.call.completed"
                    || event["action"] != "edit"
                    || event["tool"] != tool
                    || event["mutationEffect"] != "applied"
                    || event["changedFiles"] != file
                    || !none(&event["validationStatus"])
                    || meta["internalOperation"] != "edit"
                    || meta["pathCount"].as_u64() != Some(file_count)
                    || meta["filePaths"] != file
                {
                    return Err(UNSUPPORTED);
                }
                ("edit", title_edit.as_str(), tool, json!({}))
            } else if grouped && i == 2 {
                let tool =
                    json!({"name":"relai_validate","operation":title_edit,"invocationId":id});
                if event["eventType"] != "tool.call.completed"
                    || event["action"] != "validate.checks"
                    || event["tool"] != tool
                    || event["validationStatus"] != "passed"
                    || meta["internalOperation"] != "validate.checks"
                    || meta["publicAction"] != "checks"
                    || meta["pathCount"].as_u64() != Some(0)
                    || meta["validationStatus"] != "passed"
                    || meta["resultStatus"] != "passed"
                    || meta["cancelled"] != false
                    || meta["checkCount"].as_u64() != Some(1)
                    || meta["passedCount"].as_u64() != Some(1)
                    || meta["failedCount"].as_u64() != Some(0)
                    || meta["skippedCount"].as_u64() != Some(0)
                    || !none(&event["mutationEffect"])
                    || !none(&event["changedFiles"])
                {
                    return Err(UNSUPPORTED);
                }
                proves_pass(db, &row, event, &file, changed_generation, start, end)?;
                (
                    "validate.checks",
                    title_edit.as_str(),
                    tool,
                    json!({"validationStatus":"passed","checkCount":1,
                    "passedCount":1,"failedCount":0,"skippedCount":0}),
                )
            } else if checking {
                let tool = json!({"name":"relai_validate","operation":"Validation failed","invocationId":id});
                if event["eventType"] != "tool.call.completed"
                    || event["action"] != "validate.checks"
                    || event["tool"] != tool
                    || event["validationStatus"] != "failed"
                    || meta["internalOperation"] != "validate.checks"
                    || meta["publicAction"] != "checks"
                    || meta["validationStatus"] != "failed"
                    || meta["resultStatus"] != "failed"
                    || meta["cancelled"] != false
                    || meta["checkCount"].as_u64() != Some(1)
                    || meta["failedCount"].as_u64() != Some(1)
                    || meta["passedCount"].as_u64() != Some(0)
                    || meta["skippedCount"].as_u64() != Some(0)
                    || !none(&event["mutationEffect"])
                    || !none(&event["changedFiles"])
                    || event["error"] != json!({"message":RECORDED_CHECK_FAILURE,"retryable":false})
                {
                    return Err(UNSUPPORTED);
                }
                (
                    "validate.checks",
                    "Validation failed",
                    tool,
                    json!({"validationStatus":"failed","checkCount":1,
                    "failedCount":1,"passedCount":0,"skippedCount":0}),
                )
            } else if atomic {
                if event["eventType"] != "tool.call.completed"
                    || event["action"] != "checks"
                    || event["tool"] != "validate.checks"
                    || meta["internalOperation"] != "validate.checks"
                    || meta["publicAction"] != "checks"
                    || event["validationStatus"] != "passed"
                    || meta["validationStatus"] != "passed"
                    || meta["pathCount"].as_u64() != Some(0)
                    || event["completionKnown"] != true
                    || event["endReason"] != "explicit_completion"
                    || event["completionSource"] != "relai_validate:checks"
                    || event["taskSummary"] != summary
                    || !none(&event["mutationEffect"])
                    || !none(&event["changedFiles"])
                    || event["progress"]["mode"] != "determinate"
                    || event["progress"]["source"] != "workflow"
                    || event["progress"]["completedUnits"].as_u64() != Some(1)
                    || event["progress"]["totalUnits"].as_u64() != Some(1)
                    || event["progress"]["percentage"].as_u64() != Some(100)
                {
                    return Err(UNSUPPORTED);
                }
                proves_pass(db, &row, event, &file, changed_generation, start, end)?;
                // Preserve the tagged operation title without publishing
                // file paths, output, check command or raw evidence.
                (
                    "checks",
                    "Updated 1 file",
                    json!("validate.checks"),
                    json!({"validationStatus":"passed"}),
                )
            } else {
                if event["eventType"] != "task.completion.committed"
                    || event["action"] != "finish"
                    || event["tool"] != "work.finish"
                    || event["validationStatus"] != validation
                    || meta["internalOperation"] != "work.finish"
                    || meta["publicAction"] != "finish"
                    || meta["validationStatus"] != validation
                    || event["completionKnown"] != true
                    || event["completionSource"] != "relai_work:finish"
                    || event["endReason"] != "explicit_completion"
                    || event["taskSummary"] != summary
                    || !none(&event["mutationEffect"])
                    || !none(&event["changedFiles"])
                {
                    return Err(UNSUPPORTED);
                }
                ("finish", "Task completed", json!("work.finish"), json!({}))
            };
            if event["title"] != title
                || event["operation"] != title
                || meta["changedFiles"] != file
                || meta["changedFileCount"].as_u64() != Some(file_count)
            {
                return Err(UNSUPPORTED);
            }
            let mut public = json!({"schemaVersion":3,"eventId":id,"operationId":id,"taskId":task,"sessionId":task,
                "workspace":ws,"sequence":i+1,"timestamp":event["timestamp"],"category":"tool","action":action,
                "status":event["status"],"ok":event["ok"],"title":title,"operation":title,"tool":tool,"metadata":metadata});
            if i == 1 {
                public["result"] = result.clone();
            }
            public
        };
        hints.push(EventOrder::from_row(&raw_event, &show));
        visible.push(show);
    }
    if indexed.next().map_err(|_| INACCESSIBLE)?.is_some() {
        return Err(UNSUPPORTED);
    }
    let normalized = public_session(checked);
    let mut session = json!({});
    // The renderer can show the stock handoff and recorded-work counts from
    // these scalars. The changed leaf was only an internal attribution join.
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
        "changedFileCount",
        "productChangedFileCount",
        "supportArtifactCount",
        "summary",
        "resultSummary",
        "endReason",
        "plan",
    ] {
        if let Some(v) = normalized.get(k) {
            session[k] = v.clone();
        }
    }
    session["events"] = json!(visible);
    Ok(Some(HistoryReply::selected(
        json!({"ok":true,"session":session,"activity":{
       "hasMore":false,"nextCursor":{"eventTimestamp":cursor_time,"taskUpdatedAtMs":stamp,"taskId":task,"eventIndex":0},
       "totalCount":count}}),
        WireScope::Detail,
        hints,
    )))
}
