use super::*;
use crate::read_authority::live_windows::tests::{fixture, posix_replace};
use std::os::windows::fs::{symlink_dir, symlink_file};

fn sqlite(path: &Path) -> Connection {
    let db = Connection::open_with_flags_and_vfs(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        "win32-longpath",
    )
    .unwrap();
    db.busy_timeout(std::time::Duration::ZERO).unwrap();
    db
}

fn schema_read(db: &Connection) -> rusqlite::Result<i64> {
    db.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0))
}

fn unvisited(_: &WorkWriterLifetime<'_>) -> Result<()> {
    panic!("a refused slot must not enter the effect")
}

#[test]
fn real_sqlite_shared_and_exclusive_lifetimes_never_touch_state_database() {
    let (_temp, state) = fixture();
    let path = state.join(SLOT);
    assert_eq!(with_existing_producer(&state, unvisited), Err(UNAVAILABLE));
    assert_eq!(with_existing_exclusion(&state, unvisited), Err(UNAVAILABLE));
    assert!(!path.exists());

    fs::write(&path, []).unwrap();
    let ordinary = sqlite(&path);
    ordinary.execute_batch("BEGIN DEFERRED").unwrap();
    assert_eq!(schema_read(&ordinary).unwrap(), 0);
    with_existing_producer(&state, |producer| {
        producer.verify()?;
        assert_eq!(with_existing_exclusion(&state, unvisited), Err(BUSY));
        with_existing_producer(&state, |second| second.verify())?;
        fs::write(state.join("decoy"), b"inert").unwrap();
        fs::write(state.join("unpinned"), []).unwrap();
        fs::write(state.join("control"), []).unwrap();
        assert!(posix_replace(&state, "control", "unpinned"));
        assert!(!posix_replace(&state, "decoy", SLOT));
        assert!(fs::remove_file(&path).is_err());
        fs::remove_file(state.join("decoy")).unwrap();
        fs::remove_file(state.join("unpinned")).unwrap();
        producer.verify()
    })
    .unwrap();
    // Closing the native lease alone does not retire a genuine SQLite peer.
    assert_eq!(with_existing_exclusion(&state, unvisited), Err(BUSY));
    drop(ordinary);

    assert_eq!(
        with_existing_exclusion(&state, |exclusive| -> Result<()> {
            exclusive.verify()?;
            assert_eq!(with_existing_producer(&state, unvisited), Err(BUSY));
            let observer = sqlite(&path);
            observer.execute_batch("BEGIN DEFERRED").unwrap();
            assert_eq!(sql_error(schema_read(&observer).unwrap_err()), BUSY);
            Err("fixture effect refused")
        }),
        Err("fixture effect refused")
    );
    // Returning an error releases all native locks, too.
    with_existing_exclusion(&state, |exclusive| exclusive.verify()).unwrap();
    let ordinary = sqlite(&path);
    assert_eq!(schema_read(&ordinary).unwrap(), 0);
    drop(ordinary);
    assert_eq!(fs::metadata(&path).unwrap().len(), 0);
    assert_eq!(fs::read_dir(&state).unwrap().count(), 1);
    fs::remove_file(&path).unwrap();
}

#[test]
fn refuses_aliases_nonempty_slots_sidecars_and_weak_acl() {
    let (_temp, state) = fixture();
    let slot = state.join(SLOT);
    let copy = state.join("copy");
    fs::write(&copy, []).unwrap();
    fs::hard_link(&copy, &slot).unwrap();
    assert_eq!(with_existing_producer(&state, unvisited), Err(UNAVAILABLE));
    fs::remove_file(&slot).unwrap();
    symlink_file(&copy, &slot).unwrap();
    assert_eq!(with_existing_exclusion(&state, unvisited), Err(UNAVAILABLE));
    fs::remove_file(&slot).unwrap();
    fs::write(&slot, b"not an empty coordination file").unwrap();
    assert_eq!(with_existing_producer(&state, unvisited), Err(UNAVAILABLE));
    fs::write(&slot, []).unwrap();

    let link = state.with_extension("linked");
    symlink_dir(&state, &link).unwrap();
    assert_eq!(with_existing_producer(&link, unvisited), Err(UNAVAILABLE));
    fs::remove_dir(&link).unwrap();

    for suffix in ["-journal", "-wal", "-shm"] {
        let side = state.join(format!("{SLOT}{suffix}"));
        fs::write(&side, b"inert").unwrap();
        assert_eq!(with_existing_producer(&state, unvisited), Err(UNAVAILABLE));
        assert_eq!(with_existing_exclusion(&state, unvisited), Err(UNAVAILABLE));
        assert_eq!(fs::read(&side).unwrap(), b"inert");
        fs::remove_file(side).unwrap();
    }
    let icacls = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        .join("System32")
        .join("icacls.exe");
    let set_acl = |verb, group| {
        std::process::Command::new(&icacls)
            .arg(&slot)
            .args([verb, group])
            .status()
            .unwrap()
            .success()
    };
    assert!(set_acl("/grant", "*S-1-1-0:(W)"));
    let refused = with_existing_producer(&state, unvisited);
    assert!(set_acl("/remove:g", "*S-1-1-0"));
    assert_eq!(refused, Err(UNAVAILABLE));
    with_existing_producer(&state, |producer| producer.verify()).unwrap();
}

#[test]
fn actual_sqlite_handle_must_match_the_retained_slot_and_database() {
    let (_temp, state) = fixture();
    fs::write(state.join(SLOT), []).unwrap();
    fs::write(state.join(DATABASE), []).unwrap();
    let other = state.join("wrong");
    fs::write(&other, []).unwrap();
    with_existing_producer(&state, |producer| {
        assert_eq!(
            SlotLock::acquire(
                &producer.state.join("wrong"),
                &producer.slot.identity,
                Mode::Producer
            )
            .err(),
            Some(UNAVAILABLE)
        );
        let decoy = sqlite(&other);
        assert_eq!(
            producer.verified_database_identity(&decoy),
            Err(UNAVAILABLE)
        );
        let real = sqlite(&state.join(DATABASE));
        let actual = sqlite_main_identity(&real).map_err(|_| UNAVAILABLE)?;
        assert_eq!(
            producer.verified_database_identity(&real)?,
            epoch_file_identity(&actual)
        );
        producer.verify()
    })
    .unwrap();
    assert_eq!(fs::read_dir(state).unwrap().count(), 3);
}

#[test]
fn epoch_identity_keeps_all_ntfs_volume_and_identifier_bits() {
    let one = Identity(u64::MAX, [0xff; 16]);
    let two = Identity(u64::MAX, [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    let three = Identity(u64::MAX, [2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert_ne!(epoch_file_identity(&two), epoch_file_identity(&three));
    assert_eq!(
        epoch_file_identity(&one),
        "18446744073709551615:340282366920938463463374607431768211455"
    );
    for id in [&one, &two, &three] {
        let encoded = epoch_file_identity(id);
        let (volume, file) = encoded.split_once(':').unwrap();
        assert_eq!(volume.parse::<u64>().unwrap(), id.0);
        assert_eq!(file.parse::<u128>().unwrap().to_be_bytes(), id.1);
    }
}
