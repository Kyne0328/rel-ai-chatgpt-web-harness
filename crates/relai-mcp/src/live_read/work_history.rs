//! The installed, read-only Work history owner. These are display rows,
//! not grants for live Work. No pending overlay, status adoption, recovery,
//! task creation, per-Work lease, or SQLite writer belongs to this action.
use super::LiveReadProfile;
use crate::installed_action_protocol::{
    InstalledAction, InstalledPreparedAction, InstalledPreparedScope, WorkPhase,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use relai_work::read_authority::{
    CLEAR_REVISION_KEY, Connection, SETTLEMENT_KEY, fingerprint_valid,
};
use relai_work_history::{
    ACTIVITY_SUMMARY_UTF8_CAP, ActivityRow, MAX_ROWS, SHORT_UTF8_CAP, TASK_TITLE_UTF8_CAP, TaskRow,
    project_activity, project_task,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

const STALE: &str = "TASK_HISTORY_UNAVAILABLE";
const INVALID: &str = "INVALID_HISTORY_REQUEST";
const MAX_STAMP: i64 = 9_007_199_254_740_991;
const ROW_BYTES: i64 = 16 * 1024 * 1024;

// Field order is part of the existing base64url cursor. Do not serialize
// through a key-sorted Value or introduce a second history cursor format.
#[derive(Serialize, Deserialize, Debug, Eq, PartialEq)]
#[serde(untagged)]
enum Cursor {
    Tasks {
        #[serde(rename = "updatedAtMs")]
        stamp: i64,
        id: String,
    },
    Activity {
        #[serde(rename = "eventTimestamp")]
        time: String,
        #[serde(rename = "taskUpdatedAtMs")]
        stamp: i64,
        #[serde(rename = "taskId")]
        id: String,
        #[serde(rename = "eventIndex")]
        index: i64,
    },
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    scope: String,
    cursor: Cursor,
}

struct History {
    alias: String,
    principal: String,
    activity: bool,
    task: String,
    after: Option<Cursor>,
    limit: usize,
    scope: String,
}

fn trim(text: &str) -> &str {
    relai_config_domain::config::trim(text)
}

impl History {
    fn parse(
        args: &Map<String, Value>,
        actor: &str,
        aliases: &BTreeSet<String>,
    ) -> Result<Self, &'static str> {
        if !fingerprint_valid(actor) {
            return Err("AUTHORIZATION_DENIED");
        }
        if args.keys().any(|k| {
            !matches!(
                k.as_str(),
                "action"
                    | "workspace"
                    | "kind"
                    | "taskId"
                    | "limit"
                    | "cursor"
                    | "maxResponseBytes"
            )
        }) || args.get("action").and_then(Value::as_str) != Some("history")
        {
            return Err(INVALID);
        }
        let string = |key| match args.get(key) {
            Some(v) => v.as_str().ok_or(INVALID),
            None => Ok(""),
        };
        let alias = trim(string("workspace")?).to_owned();
        if alias.is_empty() || !aliases.contains(&alias) {
            return Err("AUTHORIZATION_DENIED");
        }
        let kind = if args.contains_key("kind") {
            string("kind")?
        } else {
            "tasks"
        };
        let activity = match kind {
            "tasks" => false,
            "activity" => true,
            _ => return Err(INVALID),
        };
        let task = string("taskId")?;
        if task.encode_utf16().count() > 200 || !activity && !task.is_empty() {
            return Err(INVALID);
        }
        let limit = args
            .get("limit")
            .map(|n| n.as_u64().ok_or(INVALID))
            .transpose()?
            .unwrap_or(20);
        if !(1..=MAX_ROWS as u64).contains(&limit)
            || args
                .get("maxResponseBytes")
                .is_some_and(|n| !n.as_u64().is_some_and(|v| (2048..=524288).contains(&v)))
        {
            return Err(INVALID);
        }
        let scope = URL_SAFE_NO_PAD.encode(Sha256::digest(
            serde_json::to_vec(&(&alias, actor, kind, task)).map_err(|_| INVALID)?,
        ));
        let encoded = string("cursor")?;
        let after = if encoded.is_empty() {
            None
        } else {
            if encoded.len() > 2048 {
                return Err(INVALID);
            }
            let input = URL_SAFE_NO_PAD.decode(encoded).map_err(|_| INVALID)?;
            let envelope: Envelope = serde_json::from_slice(&input).map_err(|_| INVALID)?;
            if envelope.scope != scope {
                return Err(INVALID);
            }
            let valid = match &envelope.cursor {
                Cursor::Tasks { stamp, id } => {
                    !activity && (1..=MAX_STAMP).contains(stamp) && !trim(id).is_empty()
                }
                Cursor::Activity {
                    stamp, id, index, ..
                } => {
                    activity
                        && (1..=MAX_STAMP).contains(stamp)
                        && !trim(id).is_empty()
                        && (0..=MAX_STAMP).contains(index)
                }
            };
            if !valid {
                return Err(INVALID);
            }
            Some(envelope.cursor)
        };
        Ok(Self {
            alias,
            principal: actor.into(),
            activity,
            task: trim(task).into(),
            after,
            limit: limit as usize,
            scope,
        })
    }

    fn encode(&self, cursor: Cursor) -> Result<String, &'static str> {
        let bytes = serde_json::to_vec(&Envelope {
            scope: self.scope.clone(),
            cursor,
        })
        .map_err(|_| STALE)?;
        Ok(URL_SAFE_NO_PAD.encode(bytes))
    }

    fn read(&self, db: &mut Connection) -> Result<Value, &'static str> {
        // A short ordinary WAL snapshot, not a long-lived transaction around
        // transport I/O. Check a fresh epoch after dropping that snapshot.
        let tx = db.transaction().map_err(|_| STALE)?;
        let stamp = revision(&tx)?;
        let page = if self.activity {
            self.activity_page(&tx)?
        } else {
            self.task_page(&tx)?
        };
        tx.commit().map_err(|_| STALE)?;
        Self::finish_page(db, stamp, page)
    }

    fn finish_page(db: &Connection, stamp: String, page: Value) -> Result<Value, &'static str> {
        if revision(db)? != stamp {
            return Err(STALE);
        }
        Ok(json!({"ok":true,"historyRevision":stamp,"page":page}))
    }

    fn task_page(&self, db: &Connection) -> Result<Value, &'static str> {
        let (time, id) = match self.after.as_ref() {
            Some(Cursor::Tasks { stamp, id }) => (Some(*stamp), trim(id)),
            None => (None, ""),
            _ => return Err(INVALID),
        };
        let mut stmt=db.prepare(
            "SELECT id, updated_at_ms, CASE WHEN length(CAST(payload AS BLOB)) BETWEEN 1 AND ?5 THEN payload END
             FROM task_history_summaries
             WHERE workspace=?1 AND COALESCE(json_extract(payload,'$.principalFingerprint'),'')=?2
             AND (?3 IS NULL OR updated_at_ms < ?3 OR (updated_at_ms=?3 AND id>?4))
             ORDER BY updated_at_ms DESC,id ASC LIMIT ?6"
        ).map_err(|_| STALE)?;
        let mut query = stmt
            .query((
                &self.alias,
                &self.principal,
                time,
                id,
                ROW_BYTES,
                self.limit as i64 + 1,
            ))
            .map_err(|_| STALE)?;
        let mut tasks = Vec::new();
        let mut cursor = String::new();
        let mut more = false;
        let mut seen = 0;
        while let Some(r) = query.next().map_err(|_| STALE)? {
            if seen == self.limit {
                more = true;
                break;
            }
            seen += 1;
            let id: String = r.get(0).map_err(|_| STALE)?;
            let stamp: i64 = r.get(1).map_err(|_| STALE)?;
            let raw: String = r.get(2).map_err(|_| STALE)?;
            cursor = self.encode(Cursor::Tasks {
                stamp,
                id: id.clone(),
            })?;
            // Current stored summaries have normalized v3 id/taskId/sessionId.
            // Skip unsupported retention rows without deleting or adopting them.
            let Some(row) = document(&raw) else { continue };
            if number(&row["version"]) != 3.0
                || row["id"] != id
                || row["taskId"] != id
                || row["sessionId"] != id
                || trim(&id) != id
                || id.is_empty()
            {
                continue;
            }
            tasks.push(task_row(&row, &self.alias, &cursor)?);
        }
        Ok(
            json!({"ok":true,"workspace":self.alias,"kind":"tasks","tasks":tasks,"cursor":cursor,"hasMore":more}),
        )
    }

    fn activity_page(&self, db: &Connection) -> Result<Value, &'static str> {
        let (time, stamp, id, index) = match self.after.as_ref() {
            Some(Cursor::Activity {
                time,
                stamp,
                id,
                index,
            }) => (Some(time.as_str()), *stamp, trim(id), *index),
            None => (None, 0, "", 0),
            _ => return Err(INVALID),
        };
        // Authorize through the owning summary, never the event payload or
        // an activity-supplied alias. Empty imported timestamps are real keys.
        let mut stmt=db.prepare(
            "SELECT task_id, event_timestamp, task_updated_at_ms, event_index,
                    CASE WHEN length(CAST(payload AS BLOB)) BETWEEN 1 AND ?8 THEN payload END
             FROM task_history_events AS e
             WHERE (?3='' OR task_id=?3)
               AND EXISTS (SELECT 1 FROM task_history_summaries AS s
                 WHERE s.id=e.task_id AND s.workspace=?1 AND COALESCE(json_extract(s.payload,'$.principalFingerprint'),'')=?2)
               AND (?4 IS NULL OR event_timestamp<?4
                  OR (event_timestamp=?4 AND task_updated_at_ms<?5)
                  OR (event_timestamp=?4 AND task_updated_at_ms=?5 AND task_id>?6)
                  OR (event_timestamp=?4 AND task_updated_at_ms=?5 AND task_id=?6 AND event_index<?7))
             ORDER BY event_timestamp DESC,task_updated_at_ms DESC,task_id ASC,event_index DESC LIMIT ?9"
        ).map_err(|_| STALE)?;
        let mut query = stmt
            .query((
                &self.alias,
                &self.principal,
                &self.task,
                time,
                stamp,
                id,
                index,
                ROW_BYTES,
                self.limit as i64 + 1,
            ))
            .map_err(|_| STALE)?;
        let mut entries = Vec::new();
        let mut cursor = String::new();
        let mut more = false;
        let mut seen = 0;
        while let Some(r) = query.next().map_err(|_| STALE)? {
            if seen == self.limit {
                more = true;
                break;
            }
            seen += 1;
            let id: String = r.get(0).map_err(|_| STALE)?;
            let time: String = r.get(1).map_err(|_| STALE)?;
            let stamp: i64 = r.get(2).map_err(|_| STALE)?;
            let index: i64 = r.get(3).map_err(|_| STALE)?;
            let raw: String = r.get(4).map_err(|_| STALE)?;
            cursor = self.encode(Cursor::Activity {
                time,
                stamp,
                id: id.clone(),
                index,
            })?;
            if let Some(row) = document(&raw) {
                entries.push(activity_row(&row, &id, &self.alias, &cursor)?);
            }
        }
        Ok(
            json!({"ok":true,"workspace":self.alias,"kind":"activity","entries":entries,"cursor":cursor,"hasMore":more}),
        )
    }
}

pub(super) fn revision(db: &Connection) -> Result<String, &'static str> {
    let stamp:String=db.query_row(
        "SELECT value FROM state_meta WHERE key=?1
         AND (SELECT value FROM state_meta WHERE key='schema_version')='2'
         AND (SELECT value FROM state_meta WHERE key='extension_schema_version')='6'
         AND (SELECT value FROM state_meta WHERE key=?2)='1'
         AND (SELECT value FROM state_meta WHERE key='task_history_legacy_migrated_v1') IN ('1','partial')",
        (CLEAR_REVISION_KEY,SETTLEMENT_KEY), |r|r.get(0)
    ).map_err(|_| STALE)?;
    if !stamp
        .parse::<i64>()
        .is_ok_and(|v| (0..=MAX_STAMP).contains(&v) && v.to_string() == stamp)
    {
        return Err(STALE);
    }
    Ok(stamp)
}

impl LiveReadProfile {
    pub fn prepare_work_history(
        self,
        args: &Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
        connector: bool,
    ) -> Result<InstalledAction, &'static str> {
        let history = History::parse(args, principal, &aliases)?;
        let scope = InstalledPreparedScope {
            workspace_alias: history.alias.clone(),
            work_phase: WorkPhase::Independent,
            work_id: None,
            clear_revision: None,
        };
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope,
            execute: Box::new(move |_, channel| {
                self.with_actor(true, &history.principal, &aliases, connector, |actor, _| {
                    if !actor.repository_read_aliases.contains(&history.alias) {
                        return Err("AUTHORIZATION_DENIED");
                    }
                    let db = actor.work_db.as_deref_mut().ok_or(STALE)?;
                    channel.started()?;
                    history.read(db)
                })
            }),
        }))
    }
}

struct Row {
    data: Value,
    escaped: bool,
}
impl std::ops::Deref for Row {
    type Target = Value;
    fn deref(&self) -> &Self::Target {
        &self.data
    }
}

// Stock imported records may contain an isolated UTF-16 code unit. Preserve
// only these display values, without considering them legal JSON wire strings.
// In that exceptional path double literal backslashes before protecting \uDxxx.
// There is no sentinel collision with private-use Unicode or literal "\ud800".
fn document(raw: &str) -> Option<Row> {
    if let Ok(data) = serde_json::from_str::<Value>(raw) {
        return data.is_object().then_some(Row {
            data,
            escaped: false,
        });
    }
    if !raw.contains("\\u") {
        return None;
    }
    static ESCAPES: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)\\\\|\\u(?:005c|d[89a-f][a-f0-9]{2})").unwrap()
    });
    let protected = ESCAPES.replace_all(raw, |cap: &regex::Captures| {
        let item = &cap[0];
        if item.len() == 2 || item.eq_ignore_ascii_case(r"\u005c") {
            r"\\\\".into()
        } else {
            format!("\\{item}")
        }
    });
    let data: Value = serde_json::from_str(&protected).ok()?;
    data.is_object().then_some(Row {
        data,
        escaped: true,
    })
}

fn number(value: &Value) -> f64 {
    if let Some(n) = value.as_f64() {
        return n;
    }
    value.as_str().unwrap_or("").trim().parse().unwrap_or(0.)
}
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(_) => number(v) != 0.,
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}
fn or<'a>(v: &'a Value, otherwise: &'a Value) -> &'a Value {
    if truthy(v) { v } else { otherwise }
}
fn display(v: &Value) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow::{Borrowed, Owned};
    match v {
        Value::Null => Borrowed(""),
        Value::String(s) => Borrowed(s),
        Value::Bool(b) => Borrowed(if *b { "true" } else { "false" }),
        Value::Number(_) => {
            let n = number(v);
            if n == 0. {
                Borrowed("0")
            } else if n.abs() >= 1e21 {
                Owned(format!("{n:e}").replace('e', "e+"))
            } else if n.abs() < 1e-6 {
                Owned(format!("{n:e}"))
            } else {
                Owned(n.to_string())
            }
        }
        Value::Object(_) => Borrowed("[object Object]"),
        Value::Array(values) => Owned(values.iter().map(display).collect::<Vec<_>>().join(",")),
    }
}

fn units(s: &str, escaped: bool, limit: usize) -> Vec<u16> {
    if !escaped {
        return s.encode_utf16().take(limit).collect();
    }
    let mut it = s.encode_utf16();
    let mut result = Vec::new();
    while result.len() < limit {
        let Some(unit) = it.next() else { break };
        if unit != 92 {
            result.push(unit);
            continue;
        }
        let mut tail = it.clone();
        match tail.next() {
            Some(92) => {
                result.push(92);
                it = tail;
            }
            Some(117) => {
                let digits = tail
                    .by_ref()
                    .take(4)
                    .map(|x| char::from_u32(x as u32).unwrap_or('?'))
                    .collect::<String>();
                match u16::from_str_radix(&digits, 16) {
                    Ok(v @ 0xd800..=0xdfff) if digits.len() == 4 => {
                        result.push(v);
                        it = tail;
                    }
                    _ => result.push(unit),
                }
            }
            _ => result.push(unit),
        }
    }
    result
}
fn field(row: &Row, v: &Value, cap: usize) -> Vec<u16> {
    units(&display(v), row.escaped, cap + 1)
}
fn wire(units: Vec<u16>) -> Value {
    String::from_utf16(&units)
        .map(Value::String)
        .unwrap_or_else(|_| json!({"utf16":units}))
}
fn task_title(row: &Row) -> Vec<u16> {
    let raw = display(&row["title"]);
    let clean = relai_work::redact_display_text(&raw.chars().take(100_000).collect::<String>());
    let mut short = Vec::new();
    let mut space = false;
    for unit in units(&clean, row.escaped, 100_000) {
        if unit <= 31
            || unit == 127
            || char::from_u32(unit as u32).is_some_and(|ch| trim(&ch.to_string()).is_empty())
        {
            space = !short.is_empty();
        } else {
            if space {
                short.push(32);
                space = false;
            }
            short.push(unit);
            if short.len() > 100 {
                short.truncate(99);
                while short.last() == Some(&32) {
                    short.pop();
                }
                short.push(0x2026);
                break;
            }
        }
    }
    debug_assert!(short.len() <= TASK_TITLE_UTF8_CAP);
    short
}

// The historical display policy intentionally differs from live Work
// admission: old, unsealed rows can be shown, never resumed or modified.
fn historical_status(row: &Row) -> String {
    let known = row["completionKnown"] == true;
    let cancelled = !trim(&display(&row["cancellationInitiator"])).is_empty();
    let reason = &row["endReason"];
    if !known && reason == "inactivity_window" && !cancelled {
        return "inactive".into();
    }
    let status = trim(&display(&row["status"]))
        .to_lowercase()
        .split(|c: char| c == '-' || trim(&c.to_string()).is_empty())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("_");
    match status.as_str() {
        "inactive" if known => "completed",
        "inactive" if cancelled => "cancelled",
        "inactive" if row["terminal"] == true || reason == "terminal_failure" => "failed",
        "completed_with_warnings" => "completed",
        "queued"
        | "planning"
        | "running"
        | "waiting_for_approval"
        | "blocked"
        | "validating"
        | "validation_failed"
        | "inactive"
        | "completed"
        | "failed"
        | "cancelled" => return status,
        "working" | "active" => "running",
        "waiting" | "settling" | "open" => "planning",
        "approval" | "awaiting_approval" => "waiting_for_approval",
        _ if known => "completed",
        "attention" => "failed",
        "expired" => "inactive",
        _ if number(or(&row["failures"], &row["failedToolCallCount"])) > 0.
            || !trim(&display(or(&row["errorSummary"], &row["error"]))).is_empty()
            || row["lastOutcome"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case("failed"))
            || row["ok"] == false =>
        {
            "failed"
        }
        _ if truthy(&row["endedAt"]) || truthy(&row["completedAt"]) => "cancelled",
        _ => "planning",
    }
    .into()
}

fn task_row(row: &Row, workspace: &str, cursor: &str) -> Result<Value, &'static str> {
    let short = |v: &Value| field(row, v, SHORT_UTF8_CAP);
    let item = project_task(&TaskRow {
        work_id: &short(&row["id"]),
        title: &task_title(row),
        status: &historical_status(row).encode_utf16().collect::<Vec<_>>(),
        updated_at: &short(or(&row["updatedAt"], &row["lastActivityAt"])),
        started_at: &short(&row["startedAt"]),
        ended_at: &short(&row["endedAt"]),
    })
    .ok_or(STALE)?;
    Ok(
        json!({"work_id":wire(item.work_id),"workspace":workspace,"title":wire(item.title),
        "status":wire(item.status),"updatedAt":wire(item.updated_at),"startedAt":wire(item.started_at),
        "endedAt":wire(item.ended_at),"cursor":cursor}),
    )
}

fn activity_row(row: &Row, id: &str, workspace: &str, cursor: &str) -> Result<Value, &'static str> {
    let short = |v: &Value| field(row, v, SHORT_UTF8_CAP);
    let tool = &row["tool"];
    let operation = &row["metadata"]["internalOperation"];
    let label = if tool.is_object() || tool.is_array() {
        if operation
            .as_str()
            .is_some_and(|op| OPERATIONS.contains(&op))
        {
            operation
        } else {
            &tool["name"]
        }
    } else {
        tool
    };
    let item = project_activity(&ActivityRow {
        event_id: &short(or(&row["eventId"], &row["id"])),
        operation_id: &short(&row["operationId"]),
        work_id: &short(or(&row["taskId"], &json!(id))),
        timestamp: &short(or(&row["timestamp"], &row["at"])),
        tool: &short(label),
        status: &short(&row["status"]),
        summary: &field(
            row,
            or(or(&row["summary"], &row["title"]), &Value::Null),
            ACTIVITY_SUMMARY_UTF8_CAP,
        ),
        error_code: &short(or(&row["errorCode"], &row["metadata"]["errorCode"])),
    })
    .ok_or(STALE)?;
    Ok(
        json!({"eventId":wire(item.event_id),"operationId":wire(item.operation_id),
        "work_id":wire(item.work_id),"workspace":workspace,"timestamp":wire(item.timestamp),
        "tool":wire(item.tool),"status":wire(item.status),"summary":wire(item.summary),
        "errorCode":wire(item.error_code),"cursor":cursor}),
    )
}

// Existing audit labels only. The packaged-owner contract compares this
// bounded set with the exact public operation catalog; unknown labels retain
// their ordinary tool name and cannot leak arbitrary payload metadata.
const OPERATIONS: &[&str] = &[
    "work.begin",
    "work.context",
    "work.plan",
    "work.status",
    "work.result",
    "work.history",
    "work.stop",
    "work.finish",
    "work.cancel",
    "goal.status",
    "goal.stop",
    "goal.pause",
    "goal.resume",
    "goal.update",
    "snapshot",
    "read",
    "search.text",
    "search.semantic",
    "inspect",
    "edit",
    "exec",
    "compose",
    "process.start",
    "process.read",
    "process.write",
    "process.stop",
    "process.list",
    "device.serial",
    "device.ssh",
    "ui",
    "browser",
    "desktop",
    "computer",
    "validate.checks",
    "validate.diagnostics",
    "validate.http",
    "changes.diff",
    "changes.checkpoint",
    "changes.replay",
    "changes.restore",
    "changes.tidy_plan",
    "changes.tidy_run",
    "publish.commit",
    "publish.push",
    "publish.draft_pr",
];

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    const OTHER: &str = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBA";
    const JS_CURSOR: &str = "eyJzY29wZSI6Ii01elhFcE1DRVE4SlV1VGw4MWoyVFQ2VHg2aERqYk14OXBNWHFGT1VxV2siLCJjdXJzb3IiOnsidXBkYXRlZEF0TXMiOjksImlkIjoiYSJ9fQ";

    fn database() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE state_meta(key TEXT PRIMARY KEY,value TEXT);
             INSERT INTO state_meta VALUES ('schema_version','2'),('extension_schema_version','6'),
                ('task_history_legacy_migrated_v1','partial'),('task_history_clear_revision_v1','0'),
                ('task_history_read_settlement_v1','1');
             CREATE TABLE task_history_summaries(id TEXT PRIMARY KEY,workspace TEXT,updated_at_ms INTEGER,payload TEXT);
             CREATE TABLE task_history_events(task_id TEXT,event_timestamp TEXT,task_updated_at_ms INTEGER,event_index INTEGER,payload TEXT);
             "
        ).unwrap();
        // Old, unsealed display rows must not be mistaken for live authority.
        for (id, owner, workspace, stamp, version) in [
            ("not-ours", OTHER, "sample", 30, 3),
            ("off-project", OWNER, "other", 21, 3),
            ("b", OWNER, "sample", 9, 3),
            ("a", OWNER, "sample", 9, 3),
            ("old", OWNER, "sample", 8, 2),
            ("z", OWNER, "sample", 7, 3),
        ] {
            let row = json!({"id":id,"taskId":id,"sessionId":id,"principalFingerprint":owner,"version":version,
                "title":"  Imported\n  Work  ","status":"active","startedAt":8,"lastActivityAt":"time",
                "unrelated":"not for display"});
            db.execute(
                "INSERT INTO task_history_summaries VALUES(?,?,?,?)",
                (id, workspace, stamp, row.to_string()),
            )
            .unwrap();
            for index in 0..2 {
                let event = json!({"eventId":format!("{id}-{index}"),"tool":{"name":"relai_work"},
                    "metadata":{"internalOperation":if index==1 {"work.begin"} else {"not an operation"}},
                    "status":"succeeded","title":"Imported event","workspace":"other",
                    "principalFingerprint":OWNER,"unrelated":"not for display"});
                db.execute(
                    "INSERT INTO task_history_events VALUES(?,'',?,?,?)",
                    (id, stamp, index, event.to_string()),
                )
                .unwrap();
            }
        }
        db.execute_batch("PRAGMA query_only=ON").unwrap();
        db
    }

    fn request(fields: Value, actor: &str) -> Result<History, &'static str> {
        let mut args = json!({"workspace":"sample","action":"history"});
        args.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        History::parse(
            args.as_object().unwrap(),
            actor,
            &BTreeSet::from(["sample".to_string(), "other".to_string()]),
        )
    }

    #[test]
    fn read_only_unsealed_rows_use_stock_keyset_and_principal_scope() {
        let mut db = database();
        let changes = db.total_changes();
        let first = request(json!({"limit":1}), OWNER)
            .unwrap()
            .read(&mut db)
            .unwrap();
        let page = &first["page"];
        assert_eq!(page["cursor"], JS_CURSOR);
        assert_eq!(page["hasMore"], true);
        assert_eq!(
            page["tasks"][0],
            json!({"work_id":"a","workspace":"sample","title":"Imported Work",
            "status":"running","updatedAt":"time","startedAt":"8","endedAt":"","cursor":JS_CURSOR})
        );
        for (extra, actor) in [
            (json!({"cursor":JS_CURSOR}), OTHER),
            (json!({"workspace":"other","cursor":JS_CURSOR}), OWNER),
            (json!({"kind":"activity","cursor":JS_CURSOR}), OWNER),
            (json!({"cursor":"not-cursor!"}), OWNER),
            (json!({"taskId":"a"}), OWNER),
            (json!({"limit":101}), OWNER),
            (json!({"maxResponseBytes":2047}), OWNER),
            (json!({"work_id":"a"}), OWNER),
            (json!({"action":"clear"}), OWNER),
        ] {
            assert_eq!(request(extra, actor).err(), Some(INVALID));
        }
        assert_eq!(
            request(json!({"workspace":"unlisted"}), OWNER).err(),
            Some("AUTHORIZATION_DENIED")
        );
        let next = request(json!({"limit":2,"cursor":JS_CURSOR}), OWNER)
            .unwrap()
            .read(&mut db)
            .unwrap();
        assert_eq!(next["page"]["tasks"].as_array().unwrap().len(), 1);
        assert_eq!(next["page"]["tasks"][0]["work_id"], "b");
        let end = request(json!({"cursor":next["page"]["cursor"]}), OWNER)
            .unwrap()
            .read(&mut db)
            .unwrap();
        assert_eq!(end["page"]["tasks"][0]["work_id"], "z");
        assert_eq!(end["page"]["hasMore"], false);
        assert_eq!(db.total_changes(), changes);
    }

    #[test]
    fn activity_reuses_summary_scope_and_paginates_empty_imported_timestamps() {
        let mut db = database();
        let first = request(json!({"kind":"activity","limit":1}), OWNER)
            .unwrap()
            .read(&mut db)
            .unwrap();
        let entry = &first["page"]["entries"][0];
        assert_eq!(entry["eventId"], "a-1");
        assert_eq!(entry["work_id"], "a");
        assert_eq!(entry["workspace"], "sample");
        assert_eq!(entry["tool"], "work.begin");
        assert_eq!(entry["timestamp"], "");
        assert!(!entry.to_string().contains("not for display"));
        let cursor = &entry["cursor"];
        let next = request(json!({"kind":"activity","cursor":cursor,"limit":2}), OWNER)
            .unwrap()
            .read(&mut db)
            .unwrap();
        let entries = &next["page"]["entries"];
        assert_eq!(entries[0]["eventId"], "a-0");
        assert_eq!(entries[0]["tool"], "relai_work");
        assert_eq!(entries[1]["eventId"], "b-1");
        assert_eq!(
            request(
                json!({"kind":"activity","cursor":cursor,"taskId":"a"}),
                OWNER
            )
            .err(),
            Some(INVALID)
        );
        for id in ["not-ours", "off-project"] {
            let none = request(json!({"kind":"activity","taskId":id}), OWNER)
                .unwrap()
                .read(&mut db)
                .unwrap();
            assert_eq!(none["page"]["entries"], json!([]));
            assert_eq!(none["page"]["cursor"], "");
        }
    }

    #[test]
    fn missing_changed_or_noncanonical_clear_epoch_cannot_publish_an_observed_page() {
        let mut db = database();
        let query = request(json!({}), OWNER).unwrap();
        let stamp = revision(&db).unwrap();
        let page = query.task_page(&db).unwrap();
        db.execute_batch("PRAGMA query_only=OFF; UPDATE state_meta SET value='1' WHERE key='task_history_clear_revision_v1'; PRAGMA query_only=ON").unwrap();
        assert_eq!(History::finish_page(&db, stamp, page), Err(STALE));
        for value in ["1.0", "-1", "00", "9007199254740992"] {
            db.execute_batch("PRAGMA query_only=OFF").unwrap();
            db.execute(
                "UPDATE state_meta SET value=? WHERE key=?",
                (value, CLEAR_REVISION_KEY),
            )
            .unwrap();
            db.execute_batch("PRAGMA query_only=ON").unwrap();
            assert_eq!(query.read(&mut db), Err(STALE));
        }
        for key in [
            CLEAR_REVISION_KEY,
            SETTLEMENT_KEY,
            "schema_version",
            "extension_schema_version",
            "task_history_legacy_migrated_v1",
        ] {
            let mut db = database();
            db.execute_batch("PRAGMA query_only=OFF").unwrap();
            db.execute("DELETE FROM state_meta WHERE key=?", [key])
                .unwrap();
            db.execute_batch("PRAGMA query_only=ON").unwrap();
            assert_eq!(query.read(&mut db), Err(STALE));
        }
    }

    #[test]
    fn imported_display_units_and_legacy_aliases_are_bounded_without_reinterpreting_literals() {
        let row = document(
            r#"{"status":"inactive","completionKnown":true,"title":"\ud800","summary":"\\ud800"}"#,
        )
        .unwrap();
        assert_eq!(historical_status(&row), "completed");
        assert_eq!(wire(task_title(&row)), json!({"utf16":[55296]}));
        assert_eq!(wire(field(&row, &row["summary"], 600)), r"\ud800");
        let long =
            document(&json!({"title":"雪".repeat(500),"summary":"x".repeat(900)}).to_string())
                .unwrap();
        assert_eq!(task_title(&long).len(), 100);
        let result = activity_row(&long, "old", "sample", "cursor").unwrap();
        assert!(result["summary"].as_str().unwrap().len() <= ACTIVITY_SUMMARY_UTF8_CAP);
    }
}
