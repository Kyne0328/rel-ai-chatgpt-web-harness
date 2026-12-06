//! Standalone backup from a database constructed and owned by this synthetic fixture.
#[cfg(unix)]
#[path = "../history_preflight.rs"]
mod history_preflight;

#[cfg(unix)]
mod capture {
    use super::history_preflight;
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use relai_rust::history_events::HistoryReader;
    use rusqlite::{Connection, OpenFlags};
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use std::{
        env, fs,
        fs::{File, Metadata, OpenOptions, Permissions},
        io::{self, Read},
        os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        path::Path,
        time::Duration,
    };
    use tempfile::{Builder, NamedTempFile, TempDir};

    const PREFIX: &str = "relai-native-history-backup-";
    const STAGE: &str = ".capture-stage";
    const ACTIVE: &str = "active.sqlite";
    const WAL: &str = "active.sqlite-wal";
    const OUTPUT: &str = "source.sqlite";
    const MAX_FILE: u64 = 512 * 1024;
    const MAX_WAL: u64 = 1024 * 1024;
    const BASE_DDL: &str = include_str!("../history_sql/native_fixture_extension_5.sql");
    const FINAL_DDL: &str = include_str!("../history_sql/extension_6.sql");
    const SCOPE: &str = "sample";
    const PRINCIPAL: &str = "local:trusted"; // Fixed synthetic comparator identity.
    const INITIAL: &str = "sample-initial";
    const LATEST: &str = "sample-latest";
    const SCOPE_REQUIRED: &str = "fresh_private_history_backup_fixture_required";
    const FAILED: &str = "synthetic_history_backup_failed";
    type Result<T> = std::result::Result<T, &'static str>;

    fn guard_root(root: &Path) -> Result<Metadata> {
        let tmp = Path::new("/tmp")
            .canonicalize()
            .map_err(|_| SCOPE_REQUIRED)?;
        let meta = fs::symlink_metadata(root).map_err(|_| SCOPE_REQUIRED)?;
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        if root.parent() != Some(&tmp)
            || root.canonicalize().map_err(|_| SCOPE_REQUIRED)? != root
            || !root
                .file_name()
                .and_then(|p| p.to_str())
                .and_then(|p| p.strip_prefix(PREFIX))
                .is_some_and(|p| {
                    !p.is_empty()
                        && p.len() < 96
                        && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
            || !meta.is_dir()
            || meta.uid() != uid
            || meta.mode() & 0o7777 != 0o700
        {
            return Err(SCOPE_REQUIRED);
        }
        Ok(meta)
    }

    fn identity(meta: &Metadata) -> (u64, u64, u32, u32) {
        (meta.dev(), meta.ino(), meta.uid(), meta.mode())
    }

    fn only(root: &Path, expected: Option<&str>) -> Result<()> {
        let mut names = root.read_dir().map_err(|_| SCOPE_REQUIRED)?;
        if let Some(name) = expected
            && names
                .next()
                .transpose()
                .map_err(|_| SCOPE_REQUIRED)?
                .is_none_or(|entry| entry.file_name() != name)
        {
            return Err(SCOPE_REQUIRED);
        }
        if names.next().is_some() {
            return Err(SCOPE_REQUIRED);
        }
        Ok(())
    }

    fn create_active(root: &Path, fingerprint: &str) -> Result<Connection> {
        let active = root.join(ACTIVE);
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&active)
            .map_err(|_| FAILED)?;
        let mut db = Connection::open_with_flags(
            &active,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(|_| FAILED)?;
        db.busy_timeout(Duration::ZERO).map_err(|_| FAILED)?;
        db.execute_batch(
            "PRAGMA page_size=4096; PRAGMA max_page_count=128; PRAGMA journal_mode=WAL;
             PRAGMA synchronous=FULL; PRAGMA wal_autocheckpoint=0;",
        )
        .map_err(|_| FAILED)?;
        let tx = db.transaction().map_err(|_| FAILED)?;
        tx.execute_batch(BASE_DDL).map_err(|_| FAILED)?;
        tx.execute_batch(FINAL_DDL).map_err(|_| FAILED)?;
        tx.execute_batch(
            "INSERT INTO state_meta VALUES('schema_version','2'),('extension_schema_version','6');",
        )
        .map_err(|_| FAILED)?;
        add_row(
            &tx,
            INITIAL,
            fingerprint,
            691_200_000,
            "2026-01-01T00:00:00.000Z",
        )?;
        tx.commit().map_err(|_| FAILED)?;
        let busy: u64 = db
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))
            .map_err(|_| FAILED)?;
        if busy != 0 {
            return Err(FAILED);
        }
        Ok(db)
    }

    fn add_row(db: &Connection, id: &str, fingerprint: &str, at: u64, stamp: &str) -> Result<()> {
        let payload = json!({
            "id": id, "taskId": id, "sessionId": id, "version": 3, "workspace": SCOPE,
            "principalFingerprint": fingerprint, "title": id, "status": "completed",
            "updatedAt": stamp,
            "events": [{"id": format!("{id}-event"), "timestamp": stamp,
                "summary": "history sample", "path": "synthetic-path-not-for-output"}],
        });
        db.execute(
            "INSERT INTO task_history VALUES(?1,?2,?3)",
            (id, at, payload.to_string()),
        )
        .map_err(|_| FAILED)?;
        Ok(())
    }

    fn fingerprint_file(path: &Path, max: u64) -> Result<(u64, [u8; 32])> {
        let f = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .map_err(|_| FAILED)?;
        let m = f.metadata().map_err(|_| FAILED)?;
        if !m.is_file() || m.nlink() != 1 || m.len() > max {
            return Err(FAILED);
        }
        let mut contents = Vec::new();
        f.take(max + 1)
            .read_to_end(&mut contents)
            .map_err(|_| FAILED)?;
        if contents.len() as u64 != m.len() {
            return Err(FAILED);
        }
        Ok((m.len(), Sha256::digest(contents).into()))
    }

    fn verify(stage: &Path, fingerprint: &str) -> Result<(usize, usize)> {
        let result = history_preflight::preflight(stage).map_err(|_| FAILED)?;
        if result
            != json!({"fixtureOnly":true,"readOnly":true,"catalog":"extension6_fixture",
                "schemaVersion":2,"extensionSchemaVersion":6,"assessment":"ready",
                "reason":"supported_closed_snapshot","historyReadable":true})
        {
            return Err(FAILED);
        }
        let scoped = HistoryReader::open_snapshot(&stage.join(OUTPUT)).map_err(|_| FAILED)?;
        let tasks = scoped
            .task_page(SCOPE, fingerprint, 5, None, Some(4096))
            .map_err(|_| FAILED)?;
        let activity = scoped
            .activity_page(SCOPE, fingerprint, None, 5, None, Some(4096))
            .map_err(|_| FAILED)?;
        for (value, key) in [(&tasks, "tasks"), (&activity, "entries")] {
            let rows = value[key].as_array().ok_or(FAILED)?;
            if value["ok"] != true
                || value["hasMore"] != false
                || rows.len() != 2
                || rows[0]["work_id"] != LATEST
                || rows[1]["work_id"] != INITIAL
            {
                return Err(FAILED);
            }
        }
        if activity["entries"][0]["eventId"] != format!("{LATEST}-event")
            || activity["entries"][1]["eventId"] != format!("{INITIAL}-event")
        {
            return Err(FAILED);
        }
        Ok((
            tasks["tasks"].as_array().ok_or(FAILED)?.len(),
            activity["entries"].as_array().ok_or(FAILED)?.len(),
        ))
    }

    struct Prepared {
        draft: NamedTempFile, // Clean up the temporary name before its containing directory.
        stage: TempDir,
        root: Metadata,
        counts: (usize, usize),
        bytes: (u64, [u8; 32]),
    }

    fn prepare(root: &Path) -> Result<Prepared> {
        let original = guard_root(root)?;
        only(root, None)?;
        // Fixed exclusive staging name: a second producer in the same root cannot start.
        let stage = Builder::new()
            .prefix(STAGE)
            .rand_bytes(0)
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(root)
            .map_err(|_| SCOPE_REQUIRED)?;
        let fingerprint = URL_SAFE_NO_PAD.encode(Sha256::digest(PRINCIPAL.as_bytes()));
        let db = create_active(stage.path(), &fingerprint)?;
        let active = stage.path().join(ACTIVE);
        let wal = stage.path().join(WAL);
        let checkpoint = fingerprint_file(&active, MAX_FILE)?;
        add_row(
            &db,
            LATEST,
            &fingerprint,
            777_600_000,
            "2026-01-02T00:00:00.000Z",
        )?;
        let retained_wal = fingerprint_file(&wal, MAX_WAL)?;
        if retained_wal.0 <= 32 || fingerprint_file(&active, MAX_FILE)? != checkpoint {
            return Err(FAILED);
        }

        let draft = Builder::new()
            .prefix(OUTPUT)
            .rand_bytes(0)
            .permissions(Permissions::from_mode(0o600))
            .tempfile_in(stage.path())
            .map_err(|_| FAILED)?;
        // Exactly the release's standalone capture primitive. The path is bound
        // (not interpolated) and exclusively reserved with no previous content.
        let draft_path = draft.path().to_str().ok_or(FAILED)?;
        db.execute("VACUUM INTO ?1", [draft_path])
            .map_err(|_| FAILED)?;
        if fingerprint_file(&active, MAX_FILE)? != checkpoint
            || fingerprint_file(&wal, MAX_WAL)? != retained_wal
        {
            return Err(FAILED);
        }
        let counts = verify(stage.path(), &fingerprint)?;
        let bytes = fingerprint_file(draft.path(), MAX_FILE)?;
        draft.as_file().sync_all().map_err(|_| FAILED)?;
        db.close().map_err(|_| FAILED)?;
        Ok(Prepared {
            draft,
            stage,
            root: original,
            counts,
            bytes,
        })
    }

    fn install(draft: NamedTempFile, output: &Path) -> Result<File> {
        // No-clobber atomic visibility on the same filesystem. No fallback to replace.
        draft.persist_noclobber(output).map_err(|e| {
            if e.error.kind() == io::ErrorKind::AlreadyExists {
                SCOPE_REQUIRED
            } else {
                FAILED
            }
        })
    }

    impl Prepared {
        fn publish(self, root: &Path) -> Result<Value> {
            if identity(&guard_root(root)?) != identity(&self.root) {
                return Err(SCOPE_REQUIRED);
            }
            only(root, Some(STAGE))?;
            let Self {
                draft,
                stage,
                counts,
                bytes,
                root: original,
            } = self;
            let output = root.join(OUTPUT);
            let committed = install(draft, &output)?;
            stage.close().map_err(|_| FAILED)?;
            only(root, Some(OUTPUT))?;
            let m = committed.metadata().map_err(|_| FAILED)?;
            if fingerprint_file(&output, MAX_FILE)? != bytes
                || identity(&m) != identity(&fs::symlink_metadata(&output).map_err(|_| FAILED)?)
                || m.mode() & 0o7777 != 0o600
                || m.uid() != original.uid()
            {
                return Err(FAILED);
            }
            let dir = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
                .open(root)
                .map_err(|_| FAILED)?;
            if identity(&dir.metadata().map_err(|_| FAILED)?) != identity(&original) {
                return Err(FAILED);
            }
            dir.sync_all().map_err(|_| FAILED)?;
            Ok(json!({
                "contractVersion": 1, "fixtureOnly": true, "backupPublished": true,
                "catalog": "extension6_fixture", "schemaVersion": 2, "extensionSchemaVersion": 6,
                "historyCheck": "ready", "latestCommitIncluded": true,
                "scopedTaskRows": counts.0, "scopedActivityRows": counts.1,
                "verifiedStandalone": true,
            }))
        }
    }

    pub(super) fn main() {
        let mut args = env::args_os().skip(1);
        if args.next().as_deref() != Some(std::ffi::OsStr::new("capture")) || args.next().is_some()
        {
            eprintln!("explicit_synthetic_history_backup_capture_required");
            std::process::exit(2);
        }
        let result = env::current_dir()
            .map_err(|_| SCOPE_REQUIRED)
            .and_then(|root| prepare(&root).and_then(|p| p.publish(&root)));
        match result {
            Ok(receipt) => println!("{receipt}"),
            Err(reason) => {
                eprintln!("{reason}");
                std::process::exit(1);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn root() -> TempDir {
            Builder::new()
                .prefix(PREFIX)
                .permissions(Permissions::from_mode(0o700))
                .tempdir_in(Path::new("/tmp").canonicalize().unwrap())
                .unwrap()
        }

        #[test]
        fn prepublication_conflict_keeps_claimant_file_and_cleans_owned_stage() {
            let root = root();
            let pending = prepare(root.path()).unwrap();
            let claimant = root.path().join(OUTPUT);
            fs::write(&claimant, b"competing owner publication").unwrap();
            assert_eq!(pending.publish(root.path()), Err(SCOPE_REQUIRED));
            assert_eq!(fs::read(&claimant).unwrap(), b"competing owner publication");
            assert!(only(root.path(), Some(OUTPUT)).is_ok());
        }

        #[test]
        fn atomic_install_does_not_replace_and_removes_its_draft_on_failure() {
            let root = root();
            let pending = prepare(root.path()).unwrap();
            let claimant = root.path().join(OUTPUT);
            fs::write(&claimant, b"last-moment publication").unwrap();
            let Prepared { draft, stage, .. } = pending;
            assert_eq!(install(draft, &claimant).unwrap_err(), SCOPE_REQUIRED);
            assert!(!stage.path().join(OUTPUT).exists());
            stage.close().unwrap();
            assert_eq!(fs::read(&claimant).unwrap(), b"last-moment publication");
            assert!(only(root.path(), Some(OUTPUT)).is_ok());
        }

        #[test]
        fn exclusive_stage_contention_does_not_remove_an_existing_owner() {
            let root = root();
            let pending = prepare(root.path()).unwrap();
            assert!(matches!(prepare(root.path()), Err(SCOPE_REQUIRED)));
            assert!(only(root.path(), Some(STAGE)).is_ok());
            assert!(pending.publish(root.path()).is_ok());
            assert!(only(root.path(), Some(OUTPUT)).is_ok());
        }
    }
}

#[cfg(unix)]
fn main() {
    capture::main();
}

#[cfg(not(unix))]
fn main() {
    eprintln!("synthetic_history_backup_unavailable");
    std::process::exit(2);
}
