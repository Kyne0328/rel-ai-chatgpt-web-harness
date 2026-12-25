//! Inert SQL phase test, not a native producer, initializer or publication.
use rusqlite::{
    Connection, TransactionBehavior, functions::FunctionFlags, params, types::ValueRef,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

const SCHEMA: &str = include_str!("../../../src/workWriterEpochSchema.json");
const SCHEMA_SHA256: &str = "3506c0d51b0f0c445d39f896171295470637746d43f84635a3359cb15d42b444";
const MEMBER: &str = "fixture-phase-only";
const EPOCH: &str = "not-a-production-generation";
const CLOSED: u8 = 0;
const JOINING: u8 = 1;
const ACTIVE: u8 = 2;
const RETIRING: u8 = 3;
const RETIRED: u8 = 4;

fn exercise_sqlite_phases(db: &mut Connection, verify_fixture_identity: impl Fn(&Connection)) {
    verify_fixture_identity(db);
    assert_eq!(format!("{:x}", Sha256::digest(SCHEMA)), SCHEMA_SHA256);
    let schema: Value = serde_json::from_str(SCHEMA).unwrap();
    let name = schema["memberFunction"].as_str().unwrap();
    let prefix = schema["memberPrefix"].as_str().unwrap();
    let epoch_key = schema["epochKey"].as_str().unwrap();
    let denied = schema["refusalCode"].as_str().unwrap();
    let member_key = format!("{prefix}{MEMBER}");
    let foreign_key = format!("{prefix}other-fixture-member");
    let phase = Arc::new(AtomicU8::new(CLOSED));
    let captured = Arc::clone(&phase);

    db.pragma_update(None, "trusted_schema", false).unwrap();
    // Only this inert fixture comparator is innocuous: no OS or database
    // access, external effects, reads of credentials, or production member.
    // A different callback must not inherit these SQLite function flags.
    db.create_scalar_function(
        name,
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_INNOCUOUS,
        move |ctx| {
            let requested = match ctx.get_raw(0) {
                ValueRef::Text(b"joining") => JOINING,
                ValueRef::Text(b"active") => ACTIVE,
                ValueRef::Text(b"retiring") => RETIRING,
                _ => return Ok(None),
            };
            Ok((captured.load(Ordering::Relaxed) == requested).then_some(MEMBER))
        },
    )
    .unwrap();

    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    // These memo cells are visible only in the fixture's own uncommitted
    // transaction. Deliberately use values the real issuer would refuse.
    tx.execute_batch(
        "CREATE TABLE state_meta(key TEXT PRIMARY KEY,value TEXT NOT NULL);
         CREATE TABLE task_history(id TEXT PRIMARY KEY);
         CREATE TABLE task_history_summaries(id TEXT PRIMARY KEY);
         CREATE TABLE session_policies(task_id TEXT PRIMARY KEY);
         CREATE TABLE task_integrity_tasks(task_id TEXT PRIMARY KEY);
         CREATE TABLE task_history_events(task_id TEXT PRIMARY KEY);
         CREATE TABLE work_read_handoff_leases_v1(work_id TEXT PRIMARY KEY);",
    )
    .unwrap();
    tx.execute(
        "INSERT INTO state_meta VALUES(?1,?2)",
        params![epoch_key, EPOCH],
    )
    .unwrap();
    for rule in schema["triggers"].as_array().unwrap() {
        let ddl = rule["ddl"].as_str().unwrap();
        tx.execute_batch(ddl).unwrap();
        let actual: String = tx
            .query_row(
                "SELECT sql FROM main.sqlite_schema WHERE type='trigger' AND name=?1",
                [rule["name"].as_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(actual, ddl);
    }

    let refuse = |result: rusqlite::Result<usize>| {
        assert!(result.unwrap_err().to_string().contains(denied));
    };
    let count = |sql| tx.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap();
    let member =
        |key, epoch| tx.execute("INSERT INTO state_meta VALUES(?1,?2)", params![key, epoch]);
    let delete_member = || tx.execute("DELETE FROM state_meta WHERE key=?1", [&member_key]);
    let write = || tx.execute("INSERT INTO task_history VALUES('inert-work')", []);
    let update = || {
        tx.execute(
            "UPDATE task_history SET id='unexpected' WHERE id='inert-work'",
            [],
        )
    };
    let observed = |requested: &str| -> Option<String> {
        tx.query_row(&format!("SELECT {name}(?1)"), [requested], |row| row.get(0))
            .unwrap()
    };
    let check = |current| {
        verify_fixture_identity(&tx);
        phase.store(current, Ordering::Relaxed);
        for (value, expected) in [
            ("joining", JOINING),
            ("active", ACTIVE),
            ("retiring", RETIRING),
            ("unknown", u8::MAX),
        ] {
            let expected = (current == expected).then_some(MEMBER);
            assert_eq!(observed(value).as_deref(), expected);
        }
    };

    check(CLOSED);
    refuse(member(&member_key, EPOCH));
    refuse(write());
    // A callback claiming active is insufficient without its exact member row.
    check(ACTIVE);
    refuse(write());
    check(JOINING);
    refuse(member(&foreign_key, EPOCH));
    refuse(member(&member_key, "another-epoch"));
    assert_eq!(member(&member_key, EPOCH).unwrap(), 1);
    refuse(write());
    assert_eq!(count("SELECT count(*) FROM task_history"), 0);

    check(ACTIVE);
    refuse(delete_member());
    refuse(tx.execute(
        "UPDATE state_meta SET value='changed' WHERE key=?1",
        [epoch_key],
    ));
    assert_eq!(write().unwrap(), 1);
    assert_eq!(
        count("SELECT count(*) FROM task_history WHERE id='inert-work'"),
        1
    );

    check(RETIRING);
    refuse(update());
    assert_eq!(delete_member().unwrap(), 1);
    check(RETIRED);
    refuse(update());
    refuse(member(&member_key, EPOCH));
    assert_eq!(
        count("SELECT count(*) FROM task_history WHERE id='inert-work'"),
        1
    );
    assert_eq!(count("SELECT count(*) FROM state_meta"), 1); // only the inert epoch cell
    assert_eq!(count("PRAGMA trusted_schema"), 0);
    verify_fixture_identity(&tx);
    tx.rollback().unwrap();
    verify_fixture_identity(db);
    assert_eq!(
        db.query_row("SELECT count(*) FROM main.sqlite_schema", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn exact_v2_single_connection_joins_writes_retires_and_rolls_back() {
    #[cfg(windows)]
    {
        use crate::read_authority::live_windows::{sqlite_win32_file_uri, tests::fixture};
        use crate::writer_lifetime::with_existing_producer;
        use rusqlite::OpenFlags;
        use std::fs;

        let (_temporary, state) = fixture();
        let db_path = state.join("durable-state.sqlite");
        for path in [
            state.join("work-writer-lifetime-v1.sqlite"),
            db_path.clone(),
        ] {
            fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(path)
                .unwrap();
        }
        with_existing_producer(&state, |held| {
            let uri = sqlite_win32_file_uri(&db_path).map_err(|_| "invalid fixture path")?;
            let mut db = Connection::open_with_flags_and_vfs(
                format!("{uri}?mode=rw"),
                OpenFlags::SQLITE_OPEN_READ_WRITE
                    | OpenFlags::SQLITE_OPEN_URI
                    | OpenFlags::SQLITE_OPEN_NOFOLLOW,
                "win32-longpath",
            )
            .unwrap();
            let exact = held.verified_database_identity(&db)?;
            exercise_sqlite_phases(&mut db, |db| {
                assert_eq!(held.verified_database_identity(db).unwrap(), exact);
            });
            held.verify()
        })
        .unwrap();
    }
    #[cfg(not(windows))]
    {
        // Portable control only: no filesystem lifetime or producer proof.
        let mut db = Connection::open_in_memory().unwrap();
        exercise_sqlite_phases(&mut db, |db| assert_eq!(db.path(), Some("")));
    }
}
