//! Operator preview of one scope over the offline upgrader's closed fixture.
//! The bundle contains no mutation authority, raw history payload, or global retention totals.
use crate::{
    history_events::{HistoryReader, Result},
    history_retention::{RetentionWindow, plan},
    history_tasks::redact_display_text,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, os::unix::fs::MetadataExt, path::Path};

const KNOWN_CATALOGS: [&str; 4] = [
    // The private extension-5 -> extension-6 fixture upgrader.
    "3dfc51fa964e426ec22c9307acac321953f5a2a10b9d13c725b904edec3da073",
    // Real 1.3.0 v1 -> 2/6, with the documented retained native tables.
    // No queries in the report or retention plan consume those legacy rows.
    "b1b75cfc42662a1d4a2f9f8a5047239cba51a41d541caca67a37261b8e73c066",
    // Each of the above with the exact optional released search schema initialized.
    // Scoped history and retention read the main projections, never auxiliary search rows.
    "4976baddbeaaf8126b034d256ce7f01b88bbaa3c15ebe8d5d7bd68da68e31fc3",
    "0983a38af42e13038ca45c0bd359a5eba221bfc243487cad3988f6b973400e34",
];
const MAX_OUTPUT: usize = 8 * 1024;
const SAMPLE_SIZE: usize = 5;

fn valid_scope(workspace: &str, principal: &str) -> bool {
    !workspace.is_empty()
        && workspace.len() <= 80
        && workspace
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        && principal.len() == 43
        && URL_SAFE_NO_PAD
            .decode(principal)
            .is_ok_and(|raw| raw.len() == 32)
}

fn private_fixture(root: &Path) -> Result<fs::Metadata> {
    let file = root.join("upgraded.sqlite");
    let dir = fs::symlink_metadata(root)?;
    let m = fs::symlink_metadata(&file)?;
    // SAFETY: geteuid takes no arguments and has no memory preconditions.
    let owner = unsafe { libc::geteuid() };
    if !dir.is_dir()
        || !m.is_file()
        || root.canonicalize()? != root
        || owner != dir.uid()
        || owner != m.uid()
        || (dir.mode() | m.mode()) & 0o077 != 0
        || m.nlink() != 1
        || m.len() > 32 * 1024 * 1024
    {
        return Err("Expected the private, canonical offline upgrade fixture directory.".into());
    }
    Ok(m)
}

fn same_snapshot(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    a.dev() == b.dev()
        && a.ino() == b.ino()
        && a.len() == b.len()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
}

fn check_catalog(db: &Connection) -> Result<()> {
    let mut hasher = Sha256::new();
    let mut stmt =
        db.prepare("SELECT type,name,tbl_name,coalesce(sql,'') FROM sqlite_schema ORDER BY name")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        for i in 0..4 {
            let v = row.get_ref(i)?.as_str()?.as_bytes();
            hasher.update((v.len() as u64).to_be_bytes());
            hasher.update(v);
        }
    }
    let fingerprint = format!("{:x}", hasher.finalize());
    if !KNOWN_CATALOGS.contains(&fingerprint.as_str()) {
        return Err("Expected a catalog produced by a supported offline fixture migration.".into());
    }
    if db.query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0))? != "ok" {
        return Err("Upgraded fixture failed its integrity check.".into());
    }
    Ok(())
}

#[derive(Default)]
struct Totals {
    tasks: u64,
    events: u64,
    bytes: u64,
}

impl Totals {
    fn add(&mut self, rows: &TaskStorage) {
        self.tasks += 1;
        self.events += rows.events;
        self.bytes += rows.bytes;
    }
    fn json(&self) -> Value {
        json!({"taskRows":self.tasks,"eventRows":self.events,"logicalBytes":self.bytes})
    }
}
struct TaskStorage {
    events: u64,
    bytes: u64,
}

fn scoped_rows(
    db: &Connection,
    workspace: &str,
    principal: &str,
) -> Result<BTreeMap<String, TaskStorage>> {
    let mut stmt=db.prepare("SELECT s.id,
        (SELECT count(*) FROM task_history_events e WHERE e.task_id=s.id),
        s.bytes+(SELECT COALESCE(sum(length(CAST(e.payload AS BLOB))),0) FROM task_history_events e WHERE e.task_id=s.id)
        FROM task_history_summaries s
        WHERE s.workspace=?1 AND (CASE WHEN json_valid(s.payload) THEN json_extract(s.payload,'$.principalFingerprint') END)=?2")?;
    let mut rows = stmt.query([workspace, principal])?;
    let mut tasks = BTreeMap::new();
    while let Some(row) = rows.next()? {
        tasks.insert(
            row.get(0)?,
            TaskStorage {
                events: row.get(1)?,
                bytes: row.get(2)?,
            },
        );
    }
    Ok(tasks)
}

fn sample(page: &Value, array: &str) -> Result<Value> {
    let rows = page[array]
        .as_array()
        .ok_or("Missing scoped preview rows.")?;
    let mut entries = Vec::new();
    for row in rows {
        let mut item = row
            .as_object()
            .ok_or("Unexpected scoped preview row.")?
            .clone();
        item.remove("cursor");
        for v in item.values_mut() {
            if let Some(s) = v.as_str() {
                *v = redact_display_text(s).into();
            }
        }
        entries.push(Value::Object(item));
    }
    Ok(json!({"sample":entries,"more":page["hasMore"]==true||page["truncated"]==true}))
}

fn fit(mut report: Value) -> Result<Value> {
    while serde_json::to_vec(&report)?.len() + 1 > MAX_OUTPUT {
        let mut dropped = false;
        for (section, array, flag) in [
            ("recentActivity", "sample", "more"),
            ("recentTasks", "sample", "more"),
            ("retention", "sample", "more"),
        ] {
            if report[section][array]
                .as_array_mut()
                .is_some_and(|v| v.pop().is_some())
            {
                report[section][flag] = true.into();
                dropped = true;
                break;
            }
        }
        if !dropped {
            return Err("Cannot fit offline report in its byte budget.".into());
        }
    }
    Ok(report)
}

/// Requires exclusive ownership of a private fixture directory and a known upgraded copy.
/// The caller selects the pair locally; the principal fingerprint is a filter, not authentication.
pub fn report(
    root: &Path,
    workspace: &str,
    principal: &str,
    window: &RetentionWindow,
) -> Result<Value> {
    if !valid_scope(workspace, principal) {
        return Err(
            "Supply an explicit fixture workspace alias and canonical principal fingerprint."
                .into(),
        );
    }
    let start = private_fixture(root)?;
    let path = root.join("upgraded.sqlite");
    let reader = HistoryReader::open_snapshot(&path)?;
    reader.0.execute_batch("BEGIN DEFERRED")?; // Read transaction only.
    check_catalog(&reader.0)?;
    let prediction = plan(&path, window)?;
    let tasks = scoped_rows(&reader.0, workspace, principal)?;
    let mut before = Totals::default();
    for rows in tasks.values() {
        before.add(rows);
    }
    let mut age = 0u64;
    let mut budget = 0u64;
    let mut removed = Totals::default();
    let mut changes = Vec::new();
    for row in prediction["wouldRemoveHistory"]
        .as_array()
        .ok_or("Missing retention predictions.")?
    {
        let id = row["id"].as_str().ok_or("Invalid retention prediction.")?;
        let Some(task) = tasks.get(id) else {
            continue;
        };
        let reason = row["reason"].as_str().ok_or("Missing retention reason.")?;
        match reason {
            "age" => age += 1,
            "budget" => budget += 1,
            _ => return Err("Invalid retention reason.".into()),
        }
        if row["bytes"].as_u64() != Some(task.bytes) {
            return Err("Scoped retention arithmetic disagrees with the plan.".into());
        }
        removed.add(task);
        if changes.len() < SAMPLE_SIZE {
            changes.push(json!({"work_id":redact_display_text(id),"reason":reason,"eventRows":task.events,"logicalBytes":task.bytes}));
        }
    }
    let planned_integrity = prediction["wouldRemoveIntegrity"]
        .as_array()
        .ok_or("Missing integrity predictions.")?
        .iter()
        .filter_map(Value::as_str)
        .filter(|id| tasks.contains_key(*id))
        .count();
    let after = Totals {
        tasks: before.tasks - removed.tasks,
        events: before.events - removed.events,
        bytes: before.bytes - removed.bytes,
    };
    let task_preview = reader.task_page(workspace, principal, SAMPLE_SIZE, None, Some(4096))?;
    let activity_preview =
        reader.activity_page(workspace, principal, None, SAMPLE_SIZE, None, Some(4096))?;
    if !same_snapshot(&start, &private_fixture(root)?) {
        return Err("Snapshot changed during the report.".into());
    }
    fit(
        json!({"kind":"offlineHistoryReport","scope":"workspaceAndPrincipal","dryRun":true,"workspace":workspace,
        "schema":2,"extension":6,"storageRowsBefore":before.json(),"storageRowsAfter":after.json(),
        "retention":{"policyEvaluation":"store-wide","windowDays":window.days,"asOfMs":window.now_ms,
            "wouldRemoveForAge":age,"wouldRemoveForBudget":budget,"scopedIntegrityRowsRemoved":planned_integrity,
            "removed":removed.json(),"more":removed.tasks as usize>changes.len(),"sample":changes},
        "recentTasks":sample(&task_preview,"tasks")?,"recentActivity":sample(&activity_preview,"entries")?}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_cap_omits_sample_rows_without_changing_totals() {
        let oversized = "\u{0}".repeat(2000); // Wire JSON cost exceeds source character count.
        let result = fit(json!({
            "recentTasks":{"sample":[{"title":"keep"}],"more":false},
            "recentActivity":{"sample":[{"title":"keep"},{"title":oversized}],"more":false},
            "retention":{"sample":[{"work_id":"keep"}],"more":false},
            "storageRowsAfter":{"taskRows":23},
        }))
        .unwrap();
        assert_eq!(
            result["recentActivity"]["sample"],
            json!([{"title":"keep"}])
        );
        assert_eq!(result["recentActivity"]["more"], true);
        assert_eq!(result["recentTasks"]["more"], false);
        assert_eq!(result["retention"]["more"], false);
        assert_eq!(result["storageRowsAfter"]["taskRows"], 23);
        assert!(serde_json::to_vec(&result).unwrap().len() < MAX_OUTPUT);
    }
}
