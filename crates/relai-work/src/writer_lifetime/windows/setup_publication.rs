//! Windows-only disposable publication of the stock fresh migration catalog.
//! No settlement readiness, producer enrollment, or existing state upgrade.
use super::super::fresh_schema::STAGE;
use super::*;
use serde_json::Value;

const SCHEMA_BYTES: &[u8] = include_bytes!("../../../schema/workWriterEpochSchema.json");
const SCHEMA_SHA: &str = "3506c0d51b0f0c445d39f896171295470637746d43f84635a3359cb15d42b444";
const BAD_SETUP: &str = "inert Work writer setup refused";
// These are measurement witnesses from the actual complete stock fresh
// publisher, not SQL or authority input. Include auto-index rows and all DDL.
const STOCK_CATALOG_SHA: &str = "0a6e99d7a48eb677262ac4d5891a1a8e905af35976f4248fa72f37a5b6a6939c";
// The actual stock default-page fresh file is 188,416 bytes. Do not widen
// the independent 64 KiB preflight bounds; stream this full-schema file only.
const FRESH_FILE_LIMIT: u64 = 256 * 1024;

fn fresh_digest(mut file: &File) -> Result<[u8; 32]> {
    let expected = file.metadata().map_err(|_| BAD_SETUP)?.len();
    if !(1..=FRESH_FILE_LIMIT).contains(&expected) {
        return Err(BAD_SETUP);
    }
    file.seek(SeekFrom::Start(0)).map_err(|_| BAD_SETUP)?;
    let mut stream = file.take(FRESH_FILE_LIMIT + 1);
    let mut hash = Sha256::new();
    let mut total = 0;
    let mut buffer = [0; 8192];
    loop {
        let count = stream.read(&mut buffer).map_err(|_| BAD_SETUP)?;
        if count == 0 {
            break;
        }
        total += count as u64;
        hash.update(&buffer[..count]);
    }
    if total != expected || file.metadata().map_err(|_| BAD_SETUP)?.len() != expected {
        return Err(BAD_SETUP);
    }
    Ok(hash.finalize().into())
}

struct Schema {
    epoch_key: String,
    member_prefix: String,
    triggers: Vec<(String, String)>,
}

impl Schema {
    fn stock() -> Self {
        assert_eq!(format!("{:x}", Sha256::digest(SCHEMA_BYTES)), SCHEMA_SHA);
        let schema: Value = serde_json::from_slice(SCHEMA_BYTES).unwrap();
        let triggers: Vec<_> = schema["triggers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row["name"].as_str().unwrap().to_owned(),
                    row["ddl"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        assert_eq!(triggers.len(), 21);
        Self {
            epoch_key: schema["epochKey"].as_str().unwrap().to_owned(),
            member_prefix: schema["memberPrefix"].as_str().unwrap().to_owned(),
            triggers,
        }
    }

    fn matches(&self, db: &Connection, expected_epoch: &str) -> Result<()> {
        let mut catalog = db
            .prepare("SELECT type,name,tbl_name,sql FROM main.sqlite_schema ORDER BY name,type")
            .map_err(|_| BAD_SETUP)?;
        let rows = catalog
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(|_| BAD_SETUP)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|_| BAD_SETUP)?;
        let contents = serde_json::to_vec(&rows).map_err(|_| BAD_SETUP)?;
        if format!("{:x}", Sha256::digest(contents)) != STOCK_CATALOG_SHA {
            return Err(BAD_SETUP);
        }
        let mut metadata = db
            .prepare("SELECT key,value FROM main.state_meta ORDER BY key")
            .map_err(|_| BAD_SETUP)?;
        let observed = metadata
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|_| BAD_SETUP)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|_| BAD_SETUP)?;
        let expected = [
            ("extension_schema_version", "6"),
            ("schema_version", "2"),
            ("task_history_clear_revision_v1", "0"),
            ("task_history_event_index_v1", "1"),
            (self.epoch_key.as_str(), expected_epoch),
        ]
        .map(|(key, value)| (key.to_owned(), value.to_owned()));
        if observed != expected
            || observed
                .iter()
                .any(|(key, _)| key.starts_with(&self.member_prefix))
        {
            return Err(BAD_SETUP);
        }
        let number = |query| {
            db.query_row(query, [], |row| row.get::<_, i64>(0))
                .map_err(|_| BAD_SETUP)
        };
        let usage = |kind| {
            db.query_row(
                "SELECT bytes FROM task_history_storage_usage WHERE kind=?1",
                [kind],
                |row| row.get::<_, i64>(0),
            )
            .map_err(|_| BAD_SETUP)
        };
        if number("SELECT count(*) FROM task_history")? != 0
            || number("SELECT count(*) FROM work_read_handoff_leases_v1")? != 0
            || number("SELECT count(*) FROM task_history_storage_usage")? != 2
            || usage("history")? != 0
            || usage("events")? != 0
            || number("PRAGMA main.page_size")? != 4096
            || number("PRAGMA foreign_keys")? != 1
            || number("PRAGMA trusted_schema")? != 0
            || db
                .query_row("PRAGMA main.journal_mode", [], |row| {
                    row.get::<_, String>(0)
                })
                .map_err(|_| BAD_SETUP)?
                != "delete"
        {
            return Err(BAD_SETUP);
        }
        Ok(())
    }
}

fn fresh_epoch(id: &Identity) -> Result<String> {
    let mut uuid = [0_u8; 16];
    getrandom::fill(&mut uuid).map_err(|_| BAD_SETUP)?;
    uuid[6] = (uuid[6] & 0x0f) | 0x40;
    uuid[8] = (uuid[8] & 0x3f) | 0x80;
    let hex: String = uuid.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!(
        "2:{}-{}-{}-{}-{}:{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..],
        epoch_file_identity(id)
    ))
}

fn expect_locked(held: &WorkWriterLifetime<'_>) -> Result<()> {
    if !matches!(held.mode, Mode::Exclusion) {
        return Err(BAD_SETUP);
    }
    held.verify()
}

fn open_sqlite(path: &Path, access: OpenFlags) -> Result<Connection> {
    let db = Connection::open_with_flags_and_vfs(
        path,
        access | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        "win32-longpath",
    )
    .map_err(|_| BAD_SETUP)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON")
        .map_err(|_| BAD_SETUP)?;
    Ok(db)
}

struct Stage {
    id: Identity,
    epoch: String,
}

fn initialize_stage(held: &WorkWriterLifetime<'_>, schema: &Schema) -> Result<Stage> {
    expect_locked(held)?;
    let names = fs::read_dir(held.state)
        .and_then(|entries| {
            entries
                .map(|entry| entry.map(|x| x.file_name()))
                .collect::<io::Result<Vec<_>>>()
        })
        .map_err(|_| BAD_SETUP)?;
    if names.len() != 1 || names[0] != SLOT {
        return Err(BAD_SETUP);
    }

    // CREATE_NEW is required separately from SQLite's open-existing; a
    // conflicting name can never become this fixture's staging database.
    let path = held.state.join(STAGE);
    let created = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&path)
        .map_err(|_| BAD_SETUP)?;
    PinnedWindowsDirectory::check_owned_file(&created).map_err(|_| BAD_SETUP)?;
    let id = identity(created.as_raw_handle(), false).map_err(|_| BAD_SETUP)?;
    if !exact_namespace_named(held.state, STAGE) {
        return Err(BAD_SETUP);
    }
    let mut db = open_sqlite(&path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    if id.0 != held.directory_id.0
        || sqlite_main_identity(&db).map_err(|_| BAD_SETUP)? != id
        || !exact_namespace_named(held.state, STAGE)
    {
        return Err(BAD_SETUP);
    }
    // Run the real shared staging implementation on this same owned VFS
    // connection. The schema stage may neither reinitialize nor mint a writer.
    held.initialize_fresh_stage_schema(&mut db)?;
    assert!(held.initialize_fresh_stage_schema(&mut db).is_err());
    if sqlite_main_identity(&db).map_err(|_| BAD_SETUP)? != id {
        return Err(BAD_SETUP);
    }
    let epoch = fresh_epoch(&id)?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| BAD_SETUP)?;
    // As in the stock initializer, seal the actual epoch before installing
    // the canonical guards; no actor, membership, Work row or ready marker.
    tx.execute(
        "INSERT INTO main.state_meta(key,value) VALUES(?1,?2)",
        [&schema.epoch_key, &epoch],
    )
    .map_err(|_| BAD_SETUP)?;
    for (_, ddl) in &schema.triggers {
        tx.execute_batch(ddl).map_err(|_| BAD_SETUP)?;
    }
    schema.matches(&tx, &epoch)?;

    // Real SQL drift negative, in the same disposable transaction, restored
    // via rollback before commit. Never use a drifted database for the move.
    tx.execute_batch(
        "SAVEPOINT inert_ddl_drift; DROP TRIGGER work_writer_epoch_task_history_insert_v2",
    )
    .map_err(|_| BAD_SETUP)?;
    assert_eq!(schema.matches(&tx, &epoch), Err(BAD_SETUP));
    tx.execute_batch("ROLLBACK TO inert_ddl_drift; RELEASE inert_ddl_drift")
        .map_err(|_| BAD_SETUP)?;
    schema.matches(&tx, &epoch)?;
    tx.commit().map_err(|_| BAD_SETUP)?;
    if sqlite_main_identity(&db).map_err(|_| BAD_SETUP)? != id {
        return Err(BAD_SETUP);
    }
    db.close().map_err(|_| BAD_SETUP)?;
    drop(created);
    expect_locked(held)?;
    Ok(Stage { id, epoch })
}

fn open_witness(path: &Path) -> Result<File> {
    let witness = OpenOptions::new()
        .read(true)
        .access_mode(FILE_READ_DATA | FILE_READ_ATTRIBUTES | READ_CONTROL)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| BAD_SETUP)?;
    PinnedWindowsDirectory::check_owned_file(&witness).map_err(|_| BAD_SETUP)?;
    Ok(witness)
}

// Test-only typed receipt describes a reopened disposable generation. It
// is not serialized and conveys no authority to start or enroll a writer.
struct ReopenedV2Fixture {
    file_id: Identity,
    epoch: String,
    schema_sha: &'static str,
}

fn reopened_receipt(
    held: &WorkWriterLifetime<'_>,
    db: &Connection,
    schema: &Schema,
    stage: &Stage,
) -> Result<ReopenedV2Fixture> {
    expect_locked(held)?;
    if !exact_namespace_named(held.state, DATABASE)
        || !db.is_readonly("main").map_err(|_| BAD_SETUP)?
    {
        return Err(BAD_SETUP);
    }
    let file_id = sqlite_main_identity(db).map_err(|_| BAD_SETUP)?;
    let actual_fields = epoch_file_identity(&file_id);
    if file_id != stage.id
        || held.verified_database_identity(db)? != actual_fields
        || stage.epoch.splitn(3, ':').nth(2) != Some(actual_fields.as_str())
    {
        return Err(BAD_SETUP);
    }
    schema.matches(db, &stage.epoch)?;
    Ok(ReopenedV2Fixture {
        file_id,
        epoch: stage.epoch.clone(),
        schema_sha: SCHEMA_SHA,
    })
}

#[test]
fn fresh_fixture_reopens_exact_v2_after_owned_publication_without_ready_marker() {
    let (_temp, state) = fixture();
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(state.join(SLOT))
        .unwrap();
    with_existing_exclusion(&state, |held| {
        assert_eq!(with_existing_producer(&state, |_| Ok(())), Err(BUSY));
        let schema = Schema::stock();
        for name in [
            DATABASE,
            STAGE,
            "config.json",
            "durable-state.sqlite-wal",
            "unrecognized-orphan",
        ] {
            let path = held.state.join(name);
            std::io::Write::write_all(
                &mut OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
                    .unwrap(),
                b"inert pre-existing object",
            )
            .unwrap();
            assert!(matches!(initialize_stage(held, &schema), Err(BAD_SETUP)));
            assert_eq!(fs::read(&path).unwrap(), b"inert pre-existing object");
            fs::remove_file(path).unwrap();
        }

        let staged = initialize_stage(held, &schema)?;
        let source = held.state.join(STAGE);
        let dest = held.state.join(DATABASE);
        let witness = open_witness(&source)?;
        if !exact_namespace_named(held.state, STAGE) {
            return Err(BAD_SETUP);
        }
        let read = open_sqlite(&source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        assert!(sqlite_main_identity(&read).unwrap() == staged.id);
        assert!(identity(witness.as_raw_handle(), false).unwrap() == staged.id);
        schema.matches(&read, &staged.epoch)?;
        assert!(matches!(
            reopened_receipt(held, &read, &schema, &staged),
            Err(BAD_SETUP)
        ));
        let pinned_digest = fresh_digest(&witness)?;
        read.close().map_err(|_| BAD_SETUP)?;

        let candidate =
            reopen_delete_no_write(&witness, FILE_FLAG_WRITE_THROUGH).map_err(|_| BAD_SETUP)?;
        if !ntfs_write_through(&candidate)
            || identity(candidate.as_raw_handle(), false).map_err(|_| BAD_SETUP)? != staged.id
            || fresh_digest(&candidate)? != pinned_digest
            || !exact_namespace_named(held.state, STAGE)
        {
            return Err(BAD_SETUP);
        }
        PinnedWindowsDirectory::check_owned_file(&candidate).map_err(|_| BAD_SETUP)?;
        drop(witness);
        rename_fixture_name(held, &candidate, DATABASE).map_err(|_| BAD_SETUP)?;
        assert!(!source.exists());
        let after = open_witness(&dest)?;
        assert!(identity(after.as_raw_handle(), false).unwrap() == staged.id);
        assert_eq!(fresh_digest(&after).unwrap(), pinned_digest);
        assert_eq!(fresh_digest(&candidate).unwrap(), pinned_digest);
        drop(candidate);
        if !exact_namespace_named(held.state, DATABASE) {
            return Err(BAD_SETUP);
        }
        let reopened = open_sqlite(&dest, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let mut other_epoch = staged.epoch.clone();
        let other = if other_epoch.as_bytes()[2] == b'0' {
            "1"
        } else {
            "0"
        };
        other_epoch.replace_range(2..3, other);
        let wrong_epoch = Stage {
            id: Identity(staged.id.0, staged.id.1),
            epoch: other_epoch,
        };
        assert!(matches!(
            reopened_receipt(held, &reopened, &schema, &wrong_epoch),
            Err(BAD_SETUP)
        ));
        let receipt = reopened_receipt(held, &reopened, &schema, &staged)?;
        assert!(receipt.file_id == staged.id);
        assert_eq!(receipt.epoch, staged.epoch);
        assert_eq!(receipt.schema_sha, SCHEMA_SHA);
        reopened.close().map_err(|_| BAD_SETUP)?;
        assert_eq!(fresh_digest(&after).unwrap(), pinned_digest);
        assert!(exact_namespace_named(held.state, DATABASE));
        expect_locked(held)
    })
    .unwrap();
}
