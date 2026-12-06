//! Selected closed task events only. No I/O or source authority. Mirror the
//! released read-time sanitizers for bounded display data; never expose raw
//! commands, streams, references or a partially sanitized event.
use super::{Result, UNSUPPORTED, sanitize};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::sync::LazyLock;

const METADATA: &[&str] = &[
    "waitMs",
    "queueMode",
    "queued",
    "pathCount",
    "filePaths",
    "matchCount",
    "returnedFileCount",
    "returnedRangeCount",
    "returnedBytes",
    "changedFileCount",
    "changedFiles",
    "changedFilesTruncated",
    "validationStatus",
    "validationLevel",
    "validationLevelReason",
    "checkCount",
    "passedCount",
    "failedCount",
    "skippedCount",
    "exitCode",
    "durationMs",
    "commit",
    "commitHead",
    "branch",
    "remote",
    "processId",
    "pid",
    "status",
    "affectedItemCount",
    "warningCount",
    "retryable",
    "errorCode",
    "cacheHit",
    "operationTaskId",
    "progress",
    "currentCheck",
    "currentIndex",
    "resultStatus",
    "failedCheck",
    "cancelled",
    "internalOperation",
    "publicAction",
    "timedOut",
];
static SENSITIVE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)token|secret|password|authorization|cookie|credential|private.?key|environment|command.?env|approval|content|stdout|stderr|output|prompt|header"
).unwrap()
});

fn omitted(k: &str) -> bool {
    SENSITIVE.is_match(k)
        || matches!(
            k.to_ascii_lowercase().as_str(),
            "command"
                | "args"
                | "argv"
                | "env"
                | "cmd"
                | "script"
                | "stdin"
                | "stream"
                | "streams"
                | "trace"
                | "raw"
                | "source"
                | "sourcecode"
        )
}

fn name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 80
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

// Bound the *input*, including fields intentionally discarded. Never truncate an
// oversized input and then pretend the page or its bookmark was complete.
fn budget(v: &Value, depth: usize, nodes: &mut usize, bytes: &mut usize) -> Result<()> {
    if depth > 12 || *nodes == 0 {
        return Err(UNSUPPORTED);
    }
    *nodes -= 1;
    let mut cost = |n: usize| -> Result<()> {
        *bytes = bytes.checked_sub(n).ok_or(UNSUPPORTED)?;
        Ok(())
    };
    match v {
        Value::String(s) => {
            if s.len() <= 16 * 1024 {
                cost(s.len())?
            } else {
                return Err(UNSUPPORTED);
            }
        }
        Value::Array(a) => {
            if a.len() > 100 {
                return Err(UNSUPPORTED);
            }
            for item in a {
                budget(item, depth + 1, nodes, bytes)?
            }
        }
        Value::Object(o) => {
            if o.len() > 100 {
                return Err(UNSUPPORTED);
            }
            for (k, item) in o {
                if k.len() > 256 {
                    return Err(UNSUPPORTED);
                }
                *bytes = bytes.checked_sub(k.len()).ok_or(UNSUPPORTED)?;
                budget(item, depth + 1, nodes, bytes)?
            }
        }
        _ => (),
    }
    Ok(())
}

fn display(v: &Value, max: usize) -> Result<Value> {
    let s = v.as_str().ok_or(UNSUPPORTED)?;
    // Do not forward links, file URIs or malformed URI pass-through from
    // nested structured fields. The capture reader is deliberately narrower.
    if s.contains("://") || s.to_ascii_lowercase().contains("file:") {
        return Err(UNSUPPORTED);
    }
    Ok(json!(sanitize(s, max)))
}
fn stable(v: &Value) -> Result<Value> {
    let s = v.as_str().ok_or(UNSUPPORTED)?;
    if s.len() > 240
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:@ ".contains(&b))
    {
        return Err(UNSUPPORTED);
    }
    Ok(v.clone())
}
fn structured(v: &Value, depth: usize) -> Result<Option<Value>> {
    if v.is_null() || depth > 5 {
        return Ok(None);
    }
    Ok(Some(match v {
        Value::String(_) => display(v, 500)?,
        Value::Array(a) => Value::Array(
            a.iter()
                .map(|v| structured(v, depth + 1))
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .flatten()
                .collect(),
        ),
        Value::Object(o) => {
            let mut out = Map::new();
            for (k, v) in o {
                if omitted(k) {
                    continue;
                }
                if !name(k) || matches!(k.as_str(), "__proto__" | "prototype" | "constructor") {
                    return Err(UNSUPPORTED);
                }
                if let Some(v) = structured(v, depth + 1)? {
                    out.insert(k.clone(), v);
                }
            }
            Value::Object(out)
        }
        _ => v.clone(),
    }))
}

fn metadata_value(v: &Value, depth: usize) -> Result<Option<Value>> {
    if v.is_null() {
        return Ok(None);
    }
    if let Some(a) = v.as_array() {
        return Ok(Some(Value::Array(
            a.iter()
                .map(|i| metadata_value(i, depth + 1))
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .flatten()
                .collect(),
        )));
    }
    if v.is_object() {
        return if depth <= 4 {
            metadata(v, depth + 1)
        } else {
            Ok(None)
        };
    }
    if v.is_string() {
        return display(v, 500).map(Some);
    }
    Ok(Some(v.clone()))
}
fn timeline(v: &Value) -> Result<Option<Value>> {
    let Some(o) = v.as_object() else {
        return Ok(None);
    };
    let mut out = Map::new();
    for k in [
        "phase",
        "phaseStartedAt",
        "lastProgressAt",
        "deadlineKind",
        "terminationCertainty",
        "childExitedAt",
        "errorCode",
    ] {
        if let Some(v) = o.get(k).filter(|v| v.is_string()) {
            out.insert(k.into(), display(v, 100)?);
        }
    }
    for k in ["executed", "outputFinalizationTimedOut", "phasesTruncated"] {
        if let Some(v) = o.get(k).filter(|v| v.is_boolean()) {
            out.insert(k.into(), v.clone());
        }
    }
    let nonnegative = |v: &Value| -> Value {
        if v.as_f64().is_some_and(|n| n < 0.) {
            json!(0)
        } else {
            v.clone()
        }
    };
    for k in ["queuePosition", "queueWaitMs"] {
        if let Some(v) = o.get(k).filter(|v| v.is_number()) {
            out.insert(k.into(), nonnegative(v));
        }
    }
    if let Some(b) = o.get("blocking").and_then(Value::as_object) {
        let mut m = Map::new();
        for k in ["owner", "operationId", "taskId"] {
            if let Some(v) = b.get(k).filter(|v| v.is_string()) {
                m.insert(k.into(), display(v, 200)?);
            }
        }
        out.insert("blocking".into(), Value::Object(m));
    }
    if let Some(a) = o.get("phases").and_then(Value::as_array) {
        let mut rows = Vec::new();
        for item in a.iter().take(24).filter_map(Value::as_object) {
            let mut m = Map::new();
            for k in ["phase", "startedAt", "endedAt", "durationMs"] {
                if let Some(v) = item.get(k) {
                    if v.is_string() {
                        m.insert(k.into(), display(v, 100)?);
                    } else if k == "durationMs" && v.is_number() {
                        m.insert(k.into(), nonnegative(v));
                    }
                }
            }
            rows.push(Value::Object(m));
        }
        out.insert("phases".into(), Value::Array(rows));
    }
    Ok(Some(Value::Object(out)))
}
fn metadata(v: &Value, depth: usize) -> Result<Option<Value>> {
    if v.is_null() || depth > 4 {
        return Ok(None);
    }
    if let Some(a) = v.as_array() {
        return Ok(Some(Value::Array(
            a.iter()
                .map(|i| metadata_value(i, depth + 1))
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .flatten()
                .collect(),
        )));
    }
    let Some(o) = v.as_object() else {
        return metadata_value(v, depth + 1);
    };
    let mut m = Map::new();
    for (k, v) in o {
        if omitted(k) {
            continue;
        }
        if k == "timeline" && depth == 0 {
            if let Some(t) = timeline(v)? {
                m.insert(k.clone(), t);
            }
            continue;
        }
        if !METADATA.contains(&k.as_str()) {
            continue;
        }
        if let Some(val) = metadata_value(v, depth + 1)?
            && val != ""
            && !val.as_array().is_some_and(Vec::is_empty)
        {
            m.insert(k.clone(), val);
        }
    }
    Ok(Some(Value::Object(m)))
}
fn error(v: &Value) -> Result<Value> {
    if v.is_string() {
        return display(v, 500);
    }
    let Some(o) = v.as_object() else {
        return Err(UNSUPPORTED);
    };
    let Some(msg) = ["message", "error"].iter().find_map(|k| {
        o.get(*k)
            .filter(|s| s.as_str().is_some_and(|s| !s.is_empty()))
    }) else {
        return Err(UNSUPPORTED);
    };
    let m = display(msg, 500)?;
    let mut out = json!({"message":if m==""{json!("Operation failed.")}else{m},"retryable":o.get("retryable")==Some(&Value::Bool(true))});
    if let Some(code) = o.get("code").filter(|v| !v.is_null() && **v != "") {
        out["code"] = stable(code)?;
        if out["code"].as_str().unwrap_or("").len() > 100 {
            return Err(UNSUPPORTED);
        }
    }
    Ok(out)
}
/// The tagged writer merges several ordinary successful audit receipts into
/// canonical tracker events. In a completed, no-change task, expose only the
/// original display fields for the known Start / single-file Read / Finish
/// family. This codec is reached only after the exact scoped row join.
pub(super) fn clean_scoped_observation(event: Value) -> Result<Value> {
    clean_tracker_observation(event, false)
}

pub(super) fn clean_interrupted_observation(event: Value) -> Result<Value> {
    clean_tracker_observation(event, true)
}

fn clean_tracker_observation(mut event: Value, interrupted: bool) -> Result<Value> {
    let (action, name, title) = match event["eventType"].as_str() {
        Some("task.started") => ("work.begin", "relai_work", "Task started"),
        Some("tool.call.completed") if event["action"] == "read" => {
            ("read", "relai_read", "Read 1 file")
        }
        Some("tool.call.completed") if interrupted && event["action"] == "work.plan" => {
            ("work.plan", "relai_work", "Task plan updated")
        }
        Some("task.completion.committed") if !interrupted => ("work.finish", "relai_work", "Task completed"),
        _ if interrupted => return Err(UNSUPPORTED),
        _ => return clean(event),
    };
    // Apply the *original* input budget before dropping private audit fields.
    budget(&event, 0, &mut 2048, &mut (64 * 1024))?;
    let e = event.as_object_mut().ok_or(UNSUPPORTED)?;
    let read = action == "read";
    let finish = action == "work.finish";
    let id = e.get("eventId").and_then(Value::as_str).ok_or(UNSUPPORTED)?;
    // A reflected finish write may retain the public action and compact
    // operation token instead of the tracker tool envelope. The canonical
    // task/session/operation join and explicit completion facts still apply.
    let tracker = e.get("action") == Some(&json!(action))
        && e.get("tool") == Some(&json!({"name":name,"operation":title,"invocationId":id}));
    let compact_finish = finish && e.get("action") == Some(&json!("finish"))
        && e.get("tool") == Some(&json!("work.finish"));
    let no_files = |key| e.get(key).is_none_or(|v| v.as_array().is_some_and(Vec::is_empty));
    if e.get("category") != Some(&json!("tool")) || !(tracker || compact_finish)
        || e.get("status") != Some(&json!("succeeded")) || e.get("ok") != Some(&json!(true))
        || e.get("title") != Some(&json!(title)) || e.get("operation") != Some(&json!(title))
        || e.get("operationId").and_then(Value::as_str) != Some(id)
        || !e.get("auditId").and_then(Value::as_str).is_some_and(|uuid| {
            uuid.len() == 36 && uuid.bytes().enumerate().all(|(i,c)| {
                if matches!(i, 8 | 13 | 18 | 23) { c == b'-' } else { c.is_ascii_hexdigit() }
            })
        })
        || e.get("workspace").and_then(Value::as_str).is_none()
        || e.get("taskIdentityVersion") != Some(&json!(2))
        || ["taskIdExplicit", "taskHistoryEligible", "taskResultFactsEligible"]
            .iter().any(|key| e.get(*key) != Some(&json!(true)))
        || e.get("duplicateRequest") != Some(&json!(false))
        || ["changedFiles", "taskOwnedChangedFiles", "externalChangedFiles"]
            .into_iter().any(|key| !no_files(key))
        || ["taskMutationGeneration", "taskWorkspaceGeneration", "taskValidatedMutationGeneration"]
            .iter().any(|key| e.get(*key) != Some(&json!(0)))
        || e.get("metadata").and_then(|m| m.get("changedFileCount")) != Some(&json!(0))
        || e.get("metadata").and_then(|m| m.get("internalOperation")) != Some(&json!(action))
        || (finish && (e.get("completionKnown") != Some(&json!(true))
            || e.get("endReason") != Some(&json!("explicit_completion"))
            || e.get("completionSource") != Some(&json!("relai_work:finish"))
            || e.get("validationStatus") != Some(&json!("not_required"))))
        || (!finish && ["completionKnown","endReason","completionSource","taskSummary","validationStatus"]
            .iter().any(|key| e.contains_key(*key)))
    {
        return Err(UNSUPPORTED);
    }
    let target = e.get("target").ok_or(UNSUPPORTED)?;
    let metadata = if read {
        let path = target["workspaceRelativePath"].as_str().ok_or(UNSUPPORTED)?;
        let file = path.rsplit('/').next().ok_or(UNSUPPORTED)?;
        if path.len() > 240 || !path.split('/').all(|p| !p.is_empty() && p != "." && p != ".."
            && p.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c)))
            || target != &json!({"type":"file","displayName":file,"workspaceRelativePath":path})
            || e.get("metadata").and_then(|m| m.get("filePaths")) != Some(&json!([path]))
            || e.get("metadata").and_then(|m| m.get("pathCount")) != Some(&json!(1))
            || e.get("result") != Some(&json!({"outcome":title,"affectedItemCount":1,"warningCount":0}))
        {
            return Err(UNSUPPORTED);
        }
        json!({"filePaths":[path],"pathCount":1})
    } else {
        if target != &json!({"type":"workspace"})
            || e.get("metadata").and_then(|m| m.get("pathCount")) != Some(&json!(0))
            || e.get("result") != Some(&json!({"outcome":"Completed successfully","warningCount":0}))
        {
            return Err(UNSUPPORTED);
        }
        json!({})
    };
    // Unlike the wider generic display parser, a successful observation
    // must not smuggle unrelated message/error/path/progress fields.
    const PUBLIC: &[&str] = &[
        "schemaVersion","eventId","operationId","taskId","sessionId","workspace","sequence",
        "timestamp","ts","startedAt","completedAt","durationMs","ms","category","action","status",
        "title","operation","ok","tool","target","result","metadata",
    ];
    const PRIVATE: &[&str] = &[
        "auditId","eventType","clientName","clientVersion","requestId","serverInstanceId","transportType",
        "pid","progress","duplicateRequest","taskIdentityVersion","taskIdExplicit","taskHistoryEligible",
        "taskResultFactsEligible","changedFiles","taskOwnedChangedFiles","externalChangedFiles",
        "taskMutationGeneration","taskWorkspaceGeneration","taskValidatedMutationGeneration",
        "completionKnown","completionSource","endReason","taskSummary","validationStatus",
        "summary","currentActivity","currentStage",
    ];
    if e.keys().any(|key| !PUBLIC.contains(&key.as_str())
        && !PRIVATE.contains(&key.as_str()) && !omitted(key))
    {
        return Err(UNSUPPORTED);
    }
    e.retain(|key, _| PUBLIC.contains(&key.as_str()));
    e.insert("metadata".into(), metadata);
    clean(event)
}

pub(super) fn clean(v: Value) -> Result<Value> {
    budget(&v, 0, &mut 2048, &mut (64 * 1024))?;
    let mut out = Map::new();
    for (k, v) in v.as_object().ok_or(UNSUPPORTED)? {
        if omitted(k) {
            continue;
        }
        let x = match k.as_str() {
            "metadata" => metadata(v, 0)?
                .filter(|x| x != false && x != 0 && x != "")
                .unwrap_or_else(|| json!({})),
            "title" | "summary" | "message" | "currentStage" | "currentActivity"
                if !v.is_null() =>
            {
                display(v, if k == "title" { 160 } else { 500 })?
            }
            "error" if !v.is_null() => error(v)?,
            "tool" | "target" | "result" if v.is_object() || v.is_array() => {
                structured(v, 0)?.ok_or(UNSUPPORTED)?
            }
            "tool" if v.is_string() => stable(v)?,
            "eventId" | "operationId" | "id" | "parentEventId" | "category" | "action" | "type"
            | "status" | "operation" | "workspace" | "taskId" | "sessionId" | "timestamp"
            | "ts" | "at" | "createdAt" | "startedAt" | "completedAt" => stable(v)?,
            "sequence" | "durationMs" | "schemaVersion" | "ms" if v.is_number() => v.clone(),
            "ok" if v.is_boolean() => v.clone(),
            "path" => {
                let s = v.as_str().ok_or(UNSUPPORTED)?;
                if s.starts_with('/')
                    || s.contains(['\\', ':'])
                    || s.split('/').any(|p| matches!(p, ".." | "." | ""))
                {
                    return Err(UNSUPPORTED);
                }
                display(v, 500)?
            }
            "title" | "summary" | "message" | "currentStage" | "currentActivity" | "tool"
            | "target" | "result" | "error"
                if v.is_null() =>
            {
                Value::Null
            }
            _ => return Err(UNSUPPORTED),
        };
        out.insert(k.clone(), x);
    }
    out.entry("metadata").or_insert_with(|| json!({}));
    Ok(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn release_shaped_bounded_values_and_no_raw_output() {
        let event = json!({"title":"  Task  completed ","metadata":{"branch":"main","extra":"paper",
            "progress":{"queueMode":"waiting","other":"paper"},"timeline":{"phase":" prepare ","queueWaitMs":-2}},
            "error":{"message":"  Review   required ","code":"REVIEW","extraNote":"paper"},
            "tool":{"name":"relai_read","nested":{"summary":" approved ","header":"paper"}},
            "target":{"workspaceRelativePath":"docs/sample.txt","prompt":"paper"},
            "result":{"outcome":"  saved ","list":[false,null," paper "],"extraOutput":"paper"},
            "command":"paper","stdout":"paper","stderr":"paper","args":"paper","output":"paper"});
        let out = clean(event).unwrap();
        assert_eq!(
            out,
            json!({"title":"Task completed","metadata":{"branch":"main","progress":{"queueMode":"waiting"},
            "timeline":{"phase":"prepare","queueWaitMs":0}},"error":{"message":"Review required","code":"REVIEW","retryable":false},
            "tool":{"name":"relai_read","nested":{"summary":"approved"}},
            "target":{"workspaceRelativePath":"docs/sample.txt"},"result":{"outcome":"saved","list":[false,"paper"]}})
        );
    }
    #[test]
    fn incomplete_inputs_never_return_part_of_a_page() {
        for event in [
            json!({"unknownRoot":"paper"}),
            json!({"target":{"name":"demo://local"}}),
            json!({"target":{"name":"a".repeat(16*1024+1)}}),
            json!({"metadata":{"progress":vec![1;101]}}),
            json!({"error":{"message":[]}}),
            json!({"path":"../not-a-display-path"}),
        ] {
            assert_eq!(clean(event), Err(UNSUPPORTED));
        }
        let mut deep = json!(false);
        for _ in 0..16 {
            deep = json!({"next":deep});
        }
        assert_eq!(clean(json!({"tool":deep})), Err(UNSUPPORTED));
    }
}
