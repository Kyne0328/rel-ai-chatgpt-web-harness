//! Windows-only disposable publication of the stock fresh migration catalog.
//! No settlement readiness, producer enrollment, or existing state upgrade.
use super::super::fresh_schema::{GUARD_SCHEMA_SHA, STAGE, SealedFreshStage, configure_connection};
use super::*;

const BAD_SETUP: &str = "inert Work writer setup refused";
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
    configure_connection(&db).map_err(|_| BAD_SETUP)?;
    Ok(db)
}

fn initialize_stage(held: &WorkWriterLifetime<'_>) -> Result<SealedFreshStage> {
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
    // Run the real setup path, including the seal and guards, on this
    // same owned VFS connection. A subsequent fresh call must refuse.
    let sealed = held.initialize_fresh_stage_schema(&mut db)?;
    assert!(held.initialize_fresh_stage_schema(&mut db).is_err());
    if sqlite_main_identity(&db).map_err(|_| BAD_SETUP)? != id || sealed.id != id {
        return Err(BAD_SETUP);
    }

    let unowned = db
        .execute(
            "INSERT INTO main.task_history(id,updated_at_ms,payload) VALUES('fixture',0,'{}')",
            [],
        )
        .unwrap_err();
    let error = unowned.to_string();
    assert!(
        error.contains("relai_work_writer_member_v2")
            || error.contains("WORK_WRITER_COHORT_UNAVAILABLE")
    );
    // Real SQL drift negative in this disposable file, entirely rolled back.
    db.execute_batch(
        "SAVEPOINT inert_ddl_drift; DROP TRIGGER work_writer_epoch_task_history_insert_v2",
    )
    .map_err(|_| BAD_SETUP)?;
    assert!(sealed.verify_catalog(&db).is_err());
    db.execute_batch("ROLLBACK TO inert_ddl_drift; RELEASE inert_ddl_drift")
        .map_err(|_| BAD_SETUP)?;
    sealed.verify_catalog(&db)?;
    db.close().map_err(|_| BAD_SETUP)?;
    drop(created);
    expect_locked(held)?;
    Ok(sealed)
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
    stage: &SealedFreshStage,
    expected_epoch: &str,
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
        || expected_epoch != stage.epoch
        || stage.epoch.splitn(3, ':').nth(2) != Some(actual_fields.as_str())
    {
        return Err(BAD_SETUP);
    }
    stage.verify_catalog(db)?;
    Ok(ReopenedV2Fixture {
        file_id,
        epoch: stage.epoch.clone(),
        schema_sha: GUARD_SCHEMA_SHA,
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
            assert!(matches!(initialize_stage(held), Err(BAD_SETUP)));
            assert_eq!(fs::read(&path).unwrap(), b"inert pre-existing object");
            fs::remove_file(path).unwrap();
        }

        let mut staged = initialize_stage(held)?;
        let source = held.state.join(STAGE);
        let dest = held.state.join(DATABASE);
        let witness = open_witness(&source)?;
        if !exact_namespace_named(held.state, STAGE) {
            return Err(BAD_SETUP);
        }
        let read = open_sqlite(&source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        assert!(sqlite_main_identity(&read).unwrap() == staged.id);
        assert!(identity(witness.as_raw_handle(), false).unwrap() == staged.id);
        held.verify_fresh_stage_reopen(&read, &staged)?;
        // An incorrect retained UUID for this exact file cannot pass the
        // shared readback, nor does that failure modify the private file.
        let mut other_epoch = staged.epoch.clone();
        let other = if other_epoch.as_bytes()[2] == b'0' {
            "1"
        } else {
            "0"
        };
        other_epoch.replace_range(2..3, other);
        std::mem::swap(&mut staged.epoch, &mut other_epoch);
        assert_eq!(
            held.verify_fresh_stage_reopen(&read, &staged),
            Err(UNAVAILABLE)
        );
        std::mem::swap(&mut staged.epoch, &mut other_epoch);
        held.verify_fresh_stage_reopen(&read, &staged)?;
        assert!(matches!(
            reopened_receipt(held, &read, &staged, &staged.epoch),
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
        assert!(matches!(
            reopened_receipt(held, &reopened, &staged, &other_epoch),
            Err(BAD_SETUP)
        ));
        let receipt = reopened_receipt(held, &reopened, &staged, &staged.epoch)?;
        assert!(receipt.file_id == staged.id);
        assert_eq!(receipt.epoch, staged.epoch);
        assert_eq!(receipt.schema_sha, GUARD_SCHEMA_SHA);
        reopened.close().map_err(|_| BAD_SETUP)?;
        assert_eq!(fresh_digest(&after).unwrap(), pinned_digest);
        assert!(exact_namespace_named(held.state, DATABASE));
        expect_locked(held)
    })
    .unwrap();
}
