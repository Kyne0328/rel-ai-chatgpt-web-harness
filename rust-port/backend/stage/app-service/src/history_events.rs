//! Read-only activity page over a private offline copy of a 1.3.0 database.
//! Callers must derive the workspace/principal from authorization before using this internally.
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
use std::{fs, io::Read, path::Path, time::Duration};

const MAX_PAYLOAD: usize = 1024 * 1024;
const MAX_PAGE_BYTES: usize = 4 * 1024 * 1024;
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Debug)]
pub struct Cursor {
    pub stamp: String,
    pub updated_ms: i64,
    pub task: String,
    pub index: i64,
}

impl Cursor {
    fn json(&self) -> Value {
        json!({"eventTimestamp": self.stamp, "taskUpdatedAtMs": self.updated_ms,
               "taskId": self.task, "eventIndex": self.index})
    }

    pub fn parse(value: &Value) -> Result<Self> {
        let stamp = value["eventTimestamp"]
            .as_str()
            .ok_or("Invalid event timestamp cursor.")?;
        let updated_ms = value["taskUpdatedAtMs"]
            .as_i64()
            .filter(|&x| x > 0)
            .ok_or("Invalid task timestamp cursor.")?;
        let task = value["taskId"]
            .as_str()
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .ok_or("Invalid task cursor.")?;
        let index = value["eventIndex"]
            .as_i64()
            .filter(|&x| x >= 0)
            .ok_or("Invalid event index cursor.")?;
        if stamp.len() > 256 || task.len() > 512 {
            return Err("Event cursor exceeds its size limit.".into());
        }
        Ok(Self {
            stamp: stamp.into(),
            updated_ms,
            task: task.into(),
            index,
        })
    }
}

pub struct HistoryReader(pub(crate) Connection);

impl HistoryReader {
    pub fn open_snapshot(path: &Path) -> Result<Self> {
        if !path.is_absolute()
            || fs::canonicalize(path)? != path
            || !fs::symlink_metadata(path)?.is_file()
        {
            return Err("Expected a canonical regular offline snapshot file.".into());
        }
        let name = path.file_name().ok_or("Missing database filename.")?;
        for suffix in ["-wal", "-shm", "-journal"] {
            let mut sidecar = name.to_os_string();
            sidecar.push(suffix);
            match fs::symlink_metadata(path.with_file_name(sidecar)) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Ok(_) => {
                    return Err(
                        "Use a closed, checkpointed SQLite snapshot without sidecars.".into(),
                    );
                }
                Err(e) => return Err(e.into()),
            }
        }
        let mut header = [0; 20];
        fs::File::open(path)?.read_exact(&mut header)?;
        if &header[..16] != b"SQLite format 3\0" || header[18..20] != [1, 1] {
            return Err("Expected an offline SQLite rollback-journal snapshot.".into());
        }
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(Duration::from_millis(100))?;
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
        // Exact schema versions only until older-state migrations have independent tests.
        for (key, expected) in [("schema_version", "2"), ("extension_schema_version", "6")] {
            let actual = db.query_row("SELECT value FROM state_meta WHERE key=?", [key], |r| {
                r.get::<_, String>(0)
            })?;
            if actual != expected {
                return Err("Unsupported Rel.AI state schema.".into());
            }
        }
        let count = db.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name IN
            ('task_history_summaries', 'task_history_events') AND type='table'",
            [],
            |r| r.get::<_, i64>(0),
        )?;
        if count != 2 {
            return Err("Rel.AI history projections unavailable.".into());
        }
        Ok(Self(db))
    }

    pub fn page(
        &self,
        workspace: &str,
        principal: &str,
        task: Option<&str>,
        limit: usize,
        cursor: Option<&Cursor>,
    ) -> Result<Value> {
        if workspace.trim().is_empty() || principal.trim().is_empty() {
            return Err("An explicit workspace and principal scope are required.".into());
        }
        let task = task.map(str::trim).filter(|x| !x.is_empty());
        let page_size = if limit == 0 { 100 } else { limit.min(500) };
        let mut statement = self.0.prepare(
            "SELECT event.task_id,event.workspace,event.session_id,event.event_timestamp,
                event.task_updated_at_ms,event.event_index,
                CASE WHEN length(CAST(event.payload AS BLOB))<=?9 THEN event.payload END
             FROM task_history_events AS event
             WHERE EXISTS (SELECT 1 FROM task_history_summaries AS scope
                WHERE scope.id=event.task_id AND scope.workspace=?1 AND
                  COALESCE(json_extract(scope.payload, '$.principalFingerprint'), '')=?2)
               AND (?3 IS NULL OR event.task_id=?3)
               AND (?4 IS NULL
                 OR event.event_timestamp < ?4
                 OR (event.event_timestamp=?4 AND event.task_updated_at_ms < ?5)
                 OR (event.event_timestamp=?4 AND event.task_updated_at_ms=?5 AND event.task_id > ?6)
                 OR (event.event_timestamp=?4 AND event.task_updated_at_ms=?5 AND event.task_id=?6 AND event.event_index < ?7))
             ORDER BY event.event_timestamp DESC,event.task_updated_at_ms DESC,event.task_id ASC,event.event_index DESC
             LIMIT ?8"
        )?;
        let mut rows = statement.query(params![
            workspace,
            principal,
            task,
            cursor.map(|c| &c.stamp),
            cursor.map(|c| c.updated_ms),
            cursor.map(|c| &c.task),
            cursor.map(|c| c.index),
            page_size + 1,
            MAX_PAYLOAD
        ])?;
        let mut items = Vec::new();
        let mut last = Value::Null;
        let mut seen_bytes = 0;
        for _ in 0..page_size {
            let Some(row) = rows.next()? else { break };
            let cursor = Cursor {
                stamp: row.get(3)?,
                updated_ms: row.get(4)?,
                task: row.get(0)?,
                index: row.get(5)?,
            };
            last = cursor.json();
            let payload: &str = row
                .get_ref(6)?
                .as_str()
                .map_err(|_| "History payload exceeds its limit or is not text.")?;
            seen_bytes += payload.len();
            if seen_bytes > MAX_PAGE_BYTES {
                return Err("History page exceeds its read budget; request fewer rows.".into());
            }
            let Ok(Value::Object(mut event)) = serde_json::from_str::<Value>(payload) else {
                continue;
            };
            let row_workspace: &str = row.get_ref(1)?.as_str()?;
            let row_session: &str = row.get_ref(2)?.as_str()?;
            for (key, fallback) in [
                ("workspace", row_workspace),
                ("taskId", &cursor.task),
                (
                    "sessionId",
                    if row_session.is_empty() {
                        &cursor.task
                    } else {
                        row_session
                    },
                ),
            ] {
                if event.get(key).is_none_or(|v| !truthy(v)) {
                    event.insert(key.into(), json!(fallback));
                }
            }
            event.insert("_pageCursor".into(), last.clone());
            items.push(Value::Object(event));
        }
        let has_more = rows.next()?.is_some();
        // Deliberately omit the storage helper's unscoped per-task count; the public tool did not return it.
        Ok(json!({"items":items,"cursor":last,"hasMore":has_more}))
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::String(v) => !v.is_empty(),
        Value::Number(v) => v.as_f64() != Some(0.0),
        _ => true,
    }
}
