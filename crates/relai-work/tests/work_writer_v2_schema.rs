//! Verify the exact schema consumed by the released Node writer. Creating
//! these triggers on inert memory does not authorize a writer or seed an epoch.
use rusqlite::Connection;
use serde_json::Value;
use sha2::{Digest, Sha256};

const SCHEMA: &str = include_str!("../../../src/workWriterEpochSchema.json");
// Digest of the original Node-generated metadata and ordered DDL. Hash the
// contents of the strings, not the JSON formatting or a database's page bytes.
const STOCK: &str = "5b7d3f7a86ee959baba52aa86a78ccf4936b1d412af765b8417e5519fec77b8b";

#[test]
fn exact_v2_writer_schema_opens_portably_without_enrolling() {
    let schema: Value = serde_json::from_str(SCHEMA).unwrap();
    let rules = schema["triggers"].as_array().unwrap();
    assert_eq!(rules.len(), 21);
    let db = Connection::open_in_memory().unwrap();
    db.pragma_update(None, "trusted_schema", false).unwrap();
    db.execute_batch(
        "CREATE TABLE state_meta(key TEXT PRIMARY KEY,value TEXT NOT NULL);
         CREATE TABLE task_history(id TEXT PRIMARY KEY);
         CREATE TABLE task_history_summaries(id TEXT PRIMARY KEY);
         CREATE TABLE session_policies(task_id TEXT PRIMARY KEY);
         CREATE TABLE task_integrity_tasks(task_id TEXT PRIMARY KEY);
         CREATE TABLE task_history_events(task_id TEXT PRIMARY KEY);
         CREATE TABLE work_read_handoff_leases_v1(work_id TEXT PRIMARY KEY);",
    )
    .unwrap();

    let mut digest = Sha256::new();
    for key in ["epochKey", "memberPrefix", "memberFunction", "refusalCode"] {
        digest.update(schema[key].as_str().unwrap().as_bytes());
        digest.update([0]);
    }
    for rule in rules {
        let name = rule["name"].as_str().unwrap();
        let ddl = rule["ddl"].as_str().unwrap();
        db.execute_batch(ddl).unwrap();
        let installed: String = db
            .query_row(
                "SELECT sql FROM main.sqlite_schema WHERE type='trigger' AND name=?1",
                [name],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(installed, ddl);
        for part in [name, installed.as_str()] {
            digest.update(part.as_bytes());
            digest.update([0]);
        }
    }
    assert_eq!(format!("{:x}", digest.finalize()), STOCK);
    let count = |sql| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(
        count("SELECT count(*) FROM main.sqlite_schema WHERE type='trigger'"),
        21
    );
    assert!(
        db.execute("INSERT INTO task_history VALUES('unadmitted')", [])
            .unwrap_err()
            .to_string()
            .contains(schema["memberFunction"].as_str().unwrap())
    );
    assert_eq!(count("SELECT count(*) FROM task_history"), 0);
    assert_eq!(count("SELECT count(*) FROM state_meta"), 0);
    assert_eq!(count("PRAGMA trusted_schema"), 0);
}
