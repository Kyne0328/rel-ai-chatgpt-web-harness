//! Read-only retention planning for private, closed fixtures. There is no deletion API.
use crate::history_events::{HistoryReader, Result};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, os::unix::fs::MetadataExt, path::Path};

const MB: u64 = 1024 * 1024;
const DAY: i64 = 86_400_000;

pub struct RetentionWindow {
    pub now_ms: i64,
    pub days: u32,
    pub budget_bytes: u64,
}
struct Candidate {
    id: String,
    bytes: u64,
    expired: bool,
    budget_eligible: bool,
}

fn number(db: &Connection, sql: &str) -> Result<u64> {
    Ok(db.query_row(sql, [], |r| r.get(0))?)
}
fn parsed_task(payload: &str, id: &str) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(payload) else {
        return false;
    };
    let version = v["version"]
        .as_f64()
        .or_else(|| v["version"].as_str()?.trim().parse().ok());
    version == Some(3.)
        && ["id", "taskId", "sessionId"]
            .into_iter()
            .all(|k| v[k].as_str() == Some(id))
        && !id.is_empty()
        && id == id.trim()
}
fn safe_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 160
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
    {
        return Err("Unrecognized task identifier; no retention plan returned.".into());
    }
    Ok(())
}
fn read_ownership(db: &Connection) -> Result<BTreeSet<String>> {
    let mut owners = BTreeSet::new();
    let mut stmt = db.prepare("SELECT payload FROM workspace_integrity")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let value: Value = serde_json::from_str(row.get_ref(0)?.as_str()?)
            .map_err(|_| "Unreadable ownership state; no retention plan returned.")?;
        if !value.is_object() {
            return Err("Unreadable ownership state; no retention plan returned.".into());
        }
        let Some(map) = value.get("uncommittedOwners") else {
            continue;
        };
        for values in map
            .as_object()
            .ok_or("Unexpected ownership shape; no retention plan returned.")?
            .values()
        {
            for value in values
                .as_array()
                .ok_or("Unexpected owner list; no retention plan returned.")?
            {
                let owner = value
                    .as_str()
                    .ok_or("Unexpected ownership value; no retention plan returned.")?
                    .trim();
                if !owner.is_empty() && owner != "@ambient" {
                    owners.insert(owner.to_string());
                }
            }
        }
    }
    Ok(owners)
}
fn check_measurements(db: &Connection) -> Result<u64> {
    for table in [
        "task_history",
        "task_history_summaries",
        "task_integrity_tasks",
        "workspace_integrity",
    ] {
        if number(db, &format!("SELECT count(*) FROM {table}"))? > 5000 {
            return Err("Fixture exceeds the retention row budget.".into());
        }
    }
    if number(db, "SELECT count(*) FROM task_history_events")? > 100000 {
        return Err("Fixture exceeds the retention ledger budget.".into());
    }
    // Do not guess per-task removals if a legacy writer produced stale metadata or counters.
    if number(db,"SELECT count(*) FROM task_history AS h LEFT JOIN task_history_summaries AS s ON h.id=s.id WHERE s.id IS NULL
        OR s.updated_at_ms<>h.updated_at_ms OR s.bytes<>length(CAST(h.payload AS BLOB))
        OR s.status<>(CASE WHEN json_valid(h.payload) THEN lower(COALESCE(json_extract(h.payload,'$.status'),'')) ELSE 'invalid' END)")?!=0 ||
        number(db,"SELECT count(*) FROM task_history_summaries")?!=number(db,"SELECT count(*) FROM task_history")? ||
        number(db,"SELECT count(*) FROM task_history_storage_usage")?!=2 {
        return Err("History metadata disagrees with storage; no retention plan returned.".into());
    }
    let history = number(
        db,
        "SELECT COALESCE(sum(length(CAST(payload AS BLOB))),0) FROM task_history",
    )?;
    let events = number(
        db,
        "SELECT COALESCE(sum(length(CAST(payload AS BLOB))),0) FROM task_history_events",
    )?;
    if history
        != number(
            db,
            "SELECT bytes FROM task_history_storage_usage WHERE kind='history'",
        )?
        || events
            != number(
                db,
                "SELECT bytes FROM task_history_storage_usage WHERE kind='events'",
            )?
    {
        return Err(
            "Storage counters disagree with the database; no retention plan returned.".into(),
        );
    }
    for table in [
        "task_history",
        "workspace_integrity",
        "task_integrity_tasks",
    ] {
        if number(
            db,
            &format!("SELECT count(*) FROM {table} WHERE length(CAST(payload AS BLOB))>1048576"),
        )? != 0
        {
            return Err("Fixture exceeds the retention payload limit.".into());
        }
    }
    Ok(history + events)
}
/// Compare the expected effects of release retention; never consume this report as deletion authority.
pub fn plan(path: &Path, window: &RetentionWindow) -> Result<Value> {
    if window.now_ms <= 0 || window.days == 0 {
        return Err("Explicit positive time and retention days required.".into());
    }
    let file = fs::symlink_metadata(path)?;
    let home = fs::symlink_metadata(path.parent().ok_or("Missing fixture directory.")?)?;
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    if !file.is_file()
        || !home.is_dir()
        || file.uid() != uid
        || home.uid() != uid
        || (file.mode() | home.mode()) & 0o077 != 0
        || file.nlink() != 1
        || file.len() > 32 * MB
    {
        return Err("Expected a bounded private offline fixture and owner-only directory.".into());
    }
    let reader = HistoryReader::open_snapshot(path)?;
    let db = &reader.0;
    let before = check_measurements(db)?;
    let mut after = before;
    let cutoff = window.now_ms.saturating_sub(i64::from(window.days) * DAY);
    let protected = read_ownership(db)?;
    let mut candidates = Vec::new();
    let mut excluded = 0usize;
    let mut stmt=db.prepare("SELECT s.id,s.updated_at_ms,s.status,h.payload,s.bytes+
        (SELECT COALESCE(SUM(length(CAST(e.payload AS BLOB))),0) FROM task_history_events AS e WHERE e.task_id=s.id)
        FROM task_history_summaries AS s JOIN task_history AS h ON h.id=s.id
        WHERE s.status IN ('completed','failed','cancelled','invalid') ORDER BY s.updated_at_ms ASC,s.id DESC")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let id = row.get_ref(0)?.as_str()?;
        if !parsed_task(row.get_ref(3)?.as_str()?, id) {
            excluded += 1;
            continue;
        }
        candidates.push(Candidate {
            id: id.into(),
            bytes: row.get(4)?,
            expired: row.get::<_, i64>(1)? < cutoff,
            budget_eligible: row.get_ref(2)?.as_str()? != "invalid",
        });
    }
    let mut removed = BTreeSet::new();
    let mut planned = Vec::new();
    for expired_pass in [true, false] {
        for c in &candidates {
            if !expired_pass && after <= window.budget_bytes {
                break;
            }
            if c.expired != expired_pass || (!expired_pass && !c.budget_eligible) {
                continue;
            }
            safe_id(&c.id)?;
            after = after
                .checked_sub(c.bytes)
                .ok_or("Inconsistent retained byte accounting.")?;
            removed.insert(c.id.clone());
            planned.push(
                json!({"id":c.id,"reason":if expired_pass{"age"}else{"budget"},"bytes":c.bytes}),
            );
        }
    }
    let mut integrity = Vec::new();
    let mut stmt = db.prepare(
        "SELECT i.task_id,i.payload,EXISTS(SELECT 1 FROM task_history h WHERE h.id=i.task_id)
        FROM task_integrity_tasks i ORDER BY i.task_id",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let id = row.get_ref(0)?.as_str()?;
        if protected.contains(id) || id.is_empty() {
            continue;
        }
        let present: bool = row.get(2)?;
        let terminal_orphan = !present
            && serde_json::from_str::<Value>(row.get_ref(1)?.as_str()?)
                .ok()
                .is_some_and(|v| {
                    ["completedAt", "cancelledAt"]
                        .iter()
                        .any(|k| v[*k].as_str().is_some_and(|t| !t.trim().is_empty()))
                });
        if removed.contains(id) || terminal_orphan {
            safe_id(id)?;
            integrity.push(id.to_owned());
        }
    }
    Ok(
        json!({"dryRun":true,"wouldRemoveHistory":planned,"wouldRemoveIntegrity":integrity,"storageBytesBefore":before,
        "storageBytesAfter":after,"overBudgetAfter":after>window.budget_bytes,"unreadableCandidatesRetained":excluded}),
    )
}
