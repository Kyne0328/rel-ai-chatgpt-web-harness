use super::*;
use serde_json::json;

pub(super) const WORK: &str = "work_fixture_01";

fn db() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    seed_schema(&db);
    db
}

pub(super) fn seed_schema(db: &Connection) {
    db.execute_batch(
        "CREATE TABLE state_meta(key TEXT PRIMARY KEY,value TEXT NOT NULL) STRICT;
         INSERT INTO state_meta VALUES ('schema_version','2'),('extension_schema_version','6'),
         ('task_history_read_settlement_v1','1'),('task_history_clear_revision_v1','0');
         CREATE TABLE task_history(id TEXT PRIMARY KEY,updated_at_ms INTEGER NOT NULL,payload TEXT NOT NULL) STRICT;
         CREATE TABLE task_history_summaries(id TEXT PRIMARY KEY,updated_at_ms INTEGER NOT NULL,status TEXT NOT NULL,workspace TEXT NOT NULL,payload TEXT NOT NULL) STRICT;
         CREATE TRIGGER invalidate_insert AFTER INSERT ON task_history BEGIN
           INSERT INTO state_meta VALUES('task_history_read_authority_v1:'||NEW.id,'invalidated')
           ON CONFLICT(key) DO UPDATE SET value=excluded.value;
         END;
         CREATE TRIGGER invalidate_update AFTER UPDATE ON task_history BEGIN
           INSERT INTO state_meta VALUES('task_history_read_authority_v1:'||NEW.id,'invalidated')
           ON CONFLICT(key) DO UPDATE SET value=excluded.value;
         END;
         CREATE TRIGGER invalidate_delete AFTER DELETE ON task_history BEGIN
           DELETE FROM state_meta WHERE key='task_history_read_authority_v1:'||OLD.id;
         END;",
    ).unwrap();
}

fn row(principal: &str, status: &str, alias: &str) -> String {
    json!({"version":3,"id":WORK,"taskId":WORK,"sessionId":WORK,"workspace":alias,
        "status":status,"principalFingerprint":principal,"plan":{"revision":1,"steps":[]}})
    .to_string()
}

pub(super) fn write(
    db: &mut Connection,
    stamp: i64,
    principal: &str,
    status: &str,
    alias: &str,
    settled: bool,
) {
    let tx = db.transaction().unwrap();
    let raw = row(principal, status, alias);
    tx.execute("INSERT INTO task_history VALUES(?1,?2,?3)
                ON CONFLICT(id) DO UPDATE SET updated_at_ms=excluded.updated_at_ms,payload=excluded.payload",
        params![WORK,stamp,raw]).unwrap();
    tx.execute("INSERT INTO task_history_summaries VALUES(?1,?2,?3,?4,?5)
                ON CONFLICT(id) DO UPDATE SET updated_at_ms=excluded.updated_at_ms,status=excluded.status,workspace=excluded.workspace,payload=excluded.payload",
        params![WORK,stamp,status,alias,raw]).unwrap();
    if settled {
        let key = format!("{SEAL_PREFIX}{WORK}");
        let seal = format!("v1:{stamp}:{:x}", Sha256::digest(raw.as_bytes()));
        tx.execute(
            "UPDATE state_meta SET value=?2 WHERE key=?1",
            params![key, seal],
        )
        .unwrap();
    }
    tx.commit().unwrap();
}

#[test]
fn latest_settled_owner_workspace_and_terminal_rules_are_authoritative() {
    let mut db = db();
    let owner = URL_SAFE_NO_PAD.encode([1; 32]);
    let peer = URL_SAFE_NO_PAD.encode([2; 32]);
    write(&mut db, 10, &owner, "running", "fixture", true);
    let accepted = admit_read_work(&mut db, WORK, &owner, None, ReadKind::Ordinary).unwrap();
    assert_eq!(
        (accepted.workspace(), accepted.work_id(), accepted.kind()),
        ("fixture", WORK, ReadKind::Ordinary)
    );
    assert_eq!(
        admit_read_work(&mut db, WORK, &peer, None, ReadKind::RetainedOutput).err(),
        Some(ReadWorkError::UnknownWork)
    );
    assert_eq!(
        admit_read_work(&mut db, WORK, &owner, Some("other"), ReadKind::Ordinary).err(),
        Some(ReadWorkError::WorkspaceMismatch)
    );
    write(&mut db, 11, &owner, "completed", "fixture", true);
    assert_eq!(
        admit_read_work(&mut db, WORK, &owner, None, ReadKind::Ordinary).err(),
        Some(ReadWorkError::InvalidTaskState)
    );
    assert!(
        admit_read_work(
            &mut db,
            WORK,
            &owner,
            Some("fixture"),
            ReadKind::RetainedOutput
        )
        .is_ok()
    );
}

#[test]
fn an_unsealed_legacy_writer_cannot_reopen_or_reinsert_authority() {
    let mut db = db();
    let owner = URL_SAFE_NO_PAD.encode([1; 32]);
    write(&mut db, 10, &owner, "running", "fixture", true);
    // Simulate a writer without the settlement protocol, even when its raw
    // row bytes and physical stamp are exactly the same as before.
    write(&mut db, 10, &owner, "running", "fixture", false);
    assert_eq!(
        admit_read_work(&mut db, WORK, &owner, None, ReadKind::Ordinary).err(),
        Some(ReadWorkError::HistoryUnavailable)
    );
    write(&mut db, 11, &owner, "running", "fixture", true);
    db.execute("DELETE FROM task_history WHERE id=?1", [WORK])
        .unwrap();
    write(&mut db, 11, &owner, "running", "fixture", false);
    assert_eq!(
        admit_read_work(&mut db, WORK, &owner, None, ReadKind::Ordinary).err(),
        Some(ReadWorkError::HistoryUnavailable)
    );
}

#[test]
fn workspace_scope_or_certified_state_cannot_be_inferred_from_a_row() {
    let mut db = db();
    let owner = URL_SAFE_NO_PAD.encode([1; 32]);
    write(&mut db, 10, &owner, "running", "", true);
    assert_eq!(
        admit_read_work(&mut db, WORK, &owner, Some("fixture"), ReadKind::Ordinary).err(),
        Some(ReadWorkError::WorkspaceBindingRequired)
    );
    write(&mut db, 11, &owner, "running", "fixture", true);
    db.execute(
        "UPDATE task_history_summaries SET workspace='other' WHERE id=?1",
        [WORK],
    )
    .unwrap();
    assert_eq!(
        admit_read_work(&mut db, WORK, &owner, None, ReadKind::Ordinary).err(),
        Some(ReadWorkError::HistoryUnavailable)
    );
    write(&mut db, 12, &owner, "running", "fixture", true);
    db.execute("DELETE FROM state_meta WHERE key=?1", [SETTLEMENT_KEY])
        .unwrap();
    assert_eq!(
        admit_read_work(&mut db, WORK, &owner, None, ReadKind::Ordinary).err(),
        Some(ReadWorkError::HistoryUnavailable)
    );
}

#[test]
fn active_work_only_preflights_explicit_first_binding_and_returns_exact_cas_evidence() {
    use ActiveWorkPolicy::{Bound, FirstBind};
    let mut db = db();
    let owner = URL_SAFE_NO_PAD.encode([1; 32]);
    let peer = URL_SAFE_NO_PAD.encode([2; 32]);
    write(&mut db, 41, &owner, "running", "", true);
    db.execute(
        "UPDATE state_meta SET value='7' WHERE key=?1",
        [CLEAR_REVISION_KEY],
    )
    .unwrap();
    assert_eq!(
        admit_active_work(
            &mut db,
            WORK,
            &owner,
            Bound {
                selected_workspace: Some("fixture")
            }
        )
        .err(),
        Some(ReadWorkError::WorkspaceBindingRequired)
    );
    assert_eq!(
        admit_read_work(&mut db, WORK, &owner, Some("fixture"), ReadKind::Ordinary).err(),
        Some(ReadWorkError::WorkspaceBindingRequired)
    );
    assert_eq!(
        admit_active_work(
            &mut db,
            WORK,
            &peer,
            FirstBind {
                selected_workspace: "fixture"
            }
        )
        .err(),
        Some(ReadWorkError::UnknownWork)
    );
    let scope = admit_active_work(
        &mut db,
        WORK,
        &owner,
        FirstBind {
            selected_workspace: "fixture",
        },
    )
    .unwrap();
    assert_eq!(scope.work_id(), WORK);
    assert_eq!(scope.principal_fingerprint(), &owner);
    assert_eq!(scope.previous_workspace(), None);
    assert_eq!(scope.workspace(), "fixture");
    assert_eq!((scope.updated_at_ms(), scope.clear_revision()), (41, 7));
    let raw = row(&owner, "running", "");
    assert_eq!(
        scope.payload_sha256(),
        format!("{:x}", Sha256::digest(raw.as_bytes()))
    );
    assert_eq!(scope.plan(), Some(&json!({"revision":1,"steps":[]})));
    assert_eq!(
        db.query_row(
            "SELECT payload FROM task_history WHERE id=?1",
            [WORK],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        raw,
        "preflight did not bind the work or edit its plan"
    );

    write(&mut db, 42, &owner, "running", "fixture", true);
    let bound = admit_active_work(
        &mut db,
        WORK,
        &owner,
        Bound {
            selected_workspace: None,
        },
    )
    .unwrap();
    assert_eq!(bound.previous_workspace(), Some("fixture"));
    assert_eq!(bound.workspace(), "fixture");
    assert_ne!(bound.updated_at_ms(), scope.updated_at_ms());
    assert_ne!(bound.payload_sha256(), scope.payload_sha256());
    assert_eq!(
        admit_active_work(
            &mut db,
            WORK,
            &owner,
            FirstBind {
                selected_workspace: "other"
            }
        )
        .err(),
        Some(ReadWorkError::WorkspaceMismatch)
    );
}

#[test]
fn active_work_first_binding_keeps_existing_terminal_pending_and_clear_refusals() {
    let mut db = db();
    let owner = URL_SAFE_NO_PAD.encode([1; 32]);
    let policy = ActiveWorkPolicy::FirstBind {
        selected_workspace: "fixture",
    };
    write(&mut db, 51, &owner, "completed", "", true);
    assert_eq!(
        admit_active_work(&mut db, WORK, &owner, policy).err(),
        Some(ReadWorkError::InvalidTaskState)
    );
    write(&mut db, 52, &owner, "running", "", true);
    db.execute(
        "INSERT INTO state_meta VALUES (?1,'pending')",
        [format!("{PENDING_PREFIX}{WORK}")],
    )
    .unwrap();
    assert_eq!(
        admit_active_work(&mut db, WORK, &owner, policy).err(),
        Some(ReadWorkError::HistoryUnavailable)
    );
    db.execute(
        "DELETE FROM state_meta WHERE key=?1",
        [format!("{PENDING_PREFIX}{WORK}")],
    )
    .unwrap();
    db.execute(
        "UPDATE state_meta SET value='07' WHERE key=?1",
        [CLEAR_REVISION_KEY],
    )
    .unwrap();
    assert_eq!(
        admit_active_work(&mut db, WORK, &owner, policy).err(),
        Some(ReadWorkError::HistoryUnavailable)
    );
    db.execute(
        "UPDATE state_meta SET value='8' WHERE key=?1",
        [CLEAR_REVISION_KEY],
    )
    .unwrap();
    db.execute(
        "UPDATE task_history_summaries SET workspace='other' WHERE id=?1",
        [WORK],
    )
    .unwrap();
    assert_eq!(
        admit_active_work(&mut db, WORK, &owner, policy).err(),
        Some(ReadWorkError::HistoryUnavailable)
    );
}
