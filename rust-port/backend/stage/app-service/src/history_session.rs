//! A scoped selected-work activity view over an explicitly closed history fixture.
//! Only guarded offline preview code should call this, not an authentication layer.
#[path = "history_preflight.rs"]
pub(crate) mod preflight;

use crate::history_events::HistoryReader;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::{fs, os::unix::fs::MetadataExt, path::Path};

const UNAVAILABLE_SNAPSHOT: Fault = "closed_history_snapshot_required";
const CHANGED_SNAPSHOT: Fault = "history_snapshot_changed";
const INVALID_REQUEST: Fault = "invalid_history_session_request";
const INVALID_CURSOR: Fault = "invalid_history_session_cursor";
const READ_FAILED: Fault = "history_session_read_failed";
const OVER_BUDGET: Fault = "history_session_activity_budget_exceeded";
pub type Fault = &'static str;
type Result<T> = std::result::Result<T, Fault>;

struct Query<'a> {
    workspace: &'a str,
    principal: &'a str,
    task: &'a str,
    cursor: Option<&'a str>,
    page_limit: usize,
    byte_limit: usize,
}

impl<'a> Query<'a> {
    fn parse(v: &'a Value) -> Result<Self> {
        let obj = v.as_object().ok_or(INVALID_REQUEST)?;
        if !obj.keys().all(|key| {
            [
                "workspace",
                "principalFingerprint",
                "taskId",
                "cursor",
                "limit",
                "maxResponseBytes",
            ]
            .contains(&key.as_str())
        }) {
            return Err(INVALID_REQUEST);
        }
        fn id<'v>(v: &'v Value, bytes: usize, punctuation: &[u8]) -> Result<&'v str> {
            v.as_str()
                .filter(|s| {
                    (1..=bytes).contains(&s.len())
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || punctuation.contains(&b))
                })
                .ok_or(INVALID_REQUEST)
        }
        fn number(
            obj: &Value,
            field: &str,
            default: u64,
            range: std::ops::RangeInclusive<u64>,
        ) -> Result<usize> {
            match obj.get(field) {
                None => Ok(default as usize),
                Some(v) => v
                    .as_u64()
                    .filter(|n| range.contains(n))
                    .map(|n| n as usize)
                    .ok_or(INVALID_REQUEST),
            }
        }
        let principal = v["principalFingerprint"]
            .as_str()
            .filter(|s| {
                s.len() == 43
                    && URL_SAFE_NO_PAD
                        .decode(s)
                        .is_ok_and(|bytes| bytes.len() == 32)
            })
            .ok_or(INVALID_REQUEST)?;
        let cursor = match obj.get("cursor") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let raw = v
                    .as_str()
                    .filter(|s| s.len() <= 2048)
                    .ok_or(INVALID_REQUEST)?;
                (!raw.is_empty()).then_some(raw)
            }
        };
        Ok(Self {
            workspace: id(&v["workspace"], 80, b"._-")?,
            principal,
            task: id(&v["taskId"], 200, b"._:-")?,
            cursor,
            page_limit: number(v, "limit", 20, 1..=100)?,
            byte_limit: number(v, "maxResponseBytes", 4096, 2048..=8192)?,
        })
    }
}

#[derive(Eq, PartialEq)]
struct SnapshotIdentity {
    device: u64,
    inode: u64,
    owner: u32,
    mode: u32,
    links: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}
impl SnapshotIdentity {
    fn read(path: &Path) -> Result<Self> {
        let m = fs::symlink_metadata(path).map_err(|_| UNAVAILABLE_SNAPSHOT)?;
        if !m.is_file() {
            return Err(UNAVAILABLE_SNAPSHOT);
        }
        Ok(Self {
            device: m.dev(),
            inode: m.ino(),
            owner: m.uid(),
            mode: m.mode(),
            links: m.nlink(),
            size: m.len(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        })
    }
}

fn selected(reader: &HistoryReader, q: Query<'_>) -> Result<Value> {
    // This is a read-only SQLite connection. Existence, exact count and the
    // existing public activity reader all use the same deferred transaction.
    let tx = reader.0.unchecked_transaction().map_err(|_| READ_FAILED)?;
    let scoped = tx
        .query_row(
            "SELECT 1 FROM task_history_summaries AS s JOIN task_history AS h ON h.id=s.id
         WHERE s.id=?1 AND s.workspace=?2
             AND (CASE WHEN json_valid(s.payload)
                       THEN json_extract(s.payload,'$.principalFingerprint') END)=?3
             AND (CASE WHEN length(CAST(h.payload AS BLOB))<=1048576 AND json_valid(h.payload)
                       THEN json_extract(h.payload,'$.principalFingerprint')=?3
                        AND json_extract(h.payload,'$.workspace')=?2
                        AND json_extract(h.payload,'$.version') IN (3,'3')
                        AND json_extract(h.payload,'$.id')=?1
                        AND json_extract(h.payload,'$.taskId')=?1
                        AND json_extract(h.payload,'$.sessionId')=?1 END)=1",
            params![q.task, q.workspace, q.principal],
            |_| Ok(()),
        )
        .optional()
        .map_err(|_| READ_FAILED)?;
    if scoped.is_none() {
        // Do not validate cursor context or count any rows for inaccessible work.
        return Ok(json!({
            "contractVersion":1, "fixtureOnly":true, "readOnly":true,
            "found":false, "reason":"session_unavailable",
        }));
    }
    let count = tx
        .query_row(
            "SELECT count(*) FROM task_history_events WHERE task_id=?1",
            [q.task],
            |row| row.get::<_, u64>(0),
        )
        .map_err(|_| READ_FAILED)?;
    let mut projected = reader
        .activity_page(
            q.workspace,
            q.principal,
            Some(q.task),
            q.page_limit,
            q.cursor,
            Some(q.byte_limit),
        )
        .map_err(|e| {
            if e.to_string().starts_with("Invalid history cursor") {
                INVALID_CURSOR
            } else {
                READ_FAILED
            }
        })?;
    let null_cursor = projected["cursor"].as_str() == Some("");
    let mut activity = json!({
        "entries":projected["entries"].take(),
        "page":{
            "hasMore":projected["hasMore"].take(),
            "nextCursor":if null_cursor { Value::Null } else {projected["cursor"].take()},
            "totalCount":count,
        },
    });
    for field in ["truncated", "originalBytes", "nextAction"] {
        if let Some(value) = projected.get_mut(field) {
            activity[field] = value.take();
        }
    }
    let response = json!({
        "contractVersion":1, "fixtureOnly":true, "readOnly":true, "found":true,
        "activity":activity,
    });
    if serde_json::to_vec(&response)
        .map_err(|_| READ_FAILED)?
        .len()
        + 1
        > q.byte_limit
    {
        return Err(OVER_BUDGET);
    }
    Ok(response)
}

/// Inspect exactly one selected session from a known, private closed source.sqlite.
/// Fingerprints are filters supplied by the trusted fixture harness, not credentials.
pub fn preview(root: &Path, input: &Value) -> Result<Value> {
    let query = Query::parse(input)?;
    let path = root.join("source.sqlite");
    let identity = SnapshotIdentity::read(&path)?;
    if preflight::preflight(root).map_err(|_| UNAVAILABLE_SNAPSHOT)?["historyReadable"] != true {
        return Err(UNAVAILABLE_SNAPSHOT);
    }
    let reader = HistoryReader::open_snapshot(&path).map_err(|_| UNAVAILABLE_SNAPSHOT)?;
    let result = selected(&reader, query);
    if SnapshotIdentity::read(&path)? != identity {
        return Err(CHANGED_SNAPSHOT);
    }
    result
}
