//! Fixed disposable seeder for the native selected-session status view.
#[cfg(unix)]
mod fixture {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use relai_rust::{history_session::preview, history_validation};
    use rusqlite::{Connection, OpenFlags};
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use std::{
        env, fs,
        fs::{OpenOptions, Permissions},
        io,
        os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        path::Path,
    };
    use tempfile::Builder;

    const ROOT_PREFIX: &str = "relai-native-history-session-";
    const STAGE: &str = ".session-stage";
    const SOURCE: &str = "source.sqlite";
    const MAX: u64 = 512 * 1024;
    const WORKSPACE: &str = "sample";
    const READY: &str = r#"{"fixtureOnly":true,"seeded":true,"standalone":true}"#;
    const SCOPE: &str = "fresh_private_history_session_fixture_required";
    const FAILURE: &str = "synthetic_history_session_seed_failed";
    const INITIAL: &str = include_str!("../history_sql/native_fixture_extension_5.sql");
    const CURRENT: &str = include_str!("../history_sql/extension_6.sql");

    type Result<T> = std::result::Result<T, &'static str>;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Sample {
        Legacy,
        RecordedValidation,
    }

    fn owned(root: &Path) -> Result<(u64, u64, u32)> {
        let tmp = Path::new("/tmp").canonicalize().map_err(|_| SCOPE)?;
        let m = fs::symlink_metadata(root).map_err(|_| SCOPE)?;
        // SAFETY: geteuid takes no arguments.
        let uid = unsafe { libc::geteuid() };
        if root.parent() != Some(tmp.as_path())
            || root.canonicalize().map_err(|_| SCOPE)? != root
            || !root
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_prefix(ROOT_PREFIX))
                .is_some_and(|suffix| {
                    (1..=95).contains(&suffix.len())
                        && suffix
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
            || !m.is_dir()
            || m.uid() != uid
            || m.mode() & 0o7777 != 0o700
        {
            return Err(SCOPE);
        }
        Ok((m.dev(), m.ino(), m.uid()))
    }

    fn names(root: &Path, only: Option<&str>) -> Result<()> {
        let mut entries = fs::read_dir(root).map_err(|_| SCOPE)?;
        if let Some(expected) = only
            && entries
                .next()
                .transpose()
                .map_err(|_| SCOPE)?
                .is_none_or(|entry| entry.file_name() != expected)
        {
            return Err(SCOPE);
        }
        if entries.next().is_some() {
            return Err(SCOPE);
        }
        Ok(())
    }

    fn fingerprint(principal: &str) -> String {
        URL_SAFE_NO_PAD.encode(Sha256::digest(principal.as_bytes()))
    }

    fn write_session(
        db: &Connection,
        owner: &str,
        work: &str,
        stamp: i64,
        events: Value,
        recorded_stale: bool,
    ) -> Result<()> {
        let mut payload = json!({
            "id":work,"taskId":work,"sessionId":work,"version":3,"workspace":WORKSPACE,
            "principalFingerprint":owner,"status":"completed",
            "updatedAt":"2026-01-01T00:00:00.000Z","events":events,
        });
        if recorded_stale {
            payload["validation"] = json!("stale");
        }
        db.execute(
            "INSERT INTO task_history(id,updated_at_ms,payload) VALUES(?1,?2,?3)
             ON CONFLICT(id) DO UPDATE SET updated_at_ms=excluded.updated_at_ms,payload=excluded.payload",
            (work, stamp, payload.to_string()),
        ).map_err(|_| FAILURE)?;
        Ok(())
    }

    fn seed(path: &Path, owner: &str, sample: Sample) -> Result<()> {
        let mut db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(|_| FAILURE)?;
        db.execute_batch("PRAGMA journal_mode=DELETE; PRAGMA max_page_count=128;")
            .map_err(|_| FAILURE)?;
        let tx = db.transaction().map_err(|_| FAILURE)?;
        tx.execute_batch(INITIAL).map_err(|_| FAILURE)?;
        tx.execute_batch(CURRENT).map_err(|_| FAILURE)?;
        tx.execute_batch(
            "INSERT INTO state_meta VALUES('schema_version','2'),('extension_schema_version','6');",
        )
        .map_err(|_| FAILURE)?;
        write_session(
            &tx,
            owner,
            "selected",
            10_000,
            json!([
                {"eventId":"selected-first"}, {"eventId":"selected-second"},
            ]),
            false,
        )?;
        write_session(
            &tx,
            owner,
            "selected",
            20_000,
            json!([
                {"eventId":"selected-newest","timestamp":"2026-01-01T00:00:00.000Z","summary":"Latest sample"},
            ]),
            sample == Sample::RecordedValidation,
        )?;
        write_session(&tx, owner, "empty", 30_000, json!([]), false)?;
        write_session(
            &tx,
            &fingerprint("synthetic:other-owner"),
            "unavailable",
            40_000,
            json!([
                {"eventId":"never-display-other-owner"},
            ]),
            false,
        )?;
        tx.commit().map_err(|_| FAILURE)?;
        db.close().map_err(|_| FAILURE)?;
        Ok(())
    }

    fn verify(root: &Path, owner: &str) -> Result<()> {
        let check = |work| {
            preview(
                root,
                &json!({
                    "workspace":WORKSPACE,"principalFingerprint":owner,"taskId":work,
                    "limit":1,"maxResponseBytes":2048,
                }),
            )
            .map_err(|_| FAILURE)
        };
        let latest = check("selected")?;
        if latest["found"] != true
            || latest["activity"]["page"]["hasMore"] != true
            || latest["activity"]["page"]["totalCount"] != 3
            || latest["activity"]["page"]["nextCursor"]
                .as_str()
                .is_none_or(str::is_empty)
            || latest["activity"]["entries"]
                .as_array()
                .is_none_or(|entries| entries.len() != 1)
            || latest["activity"]["entries"][0]["eventId"] != "selected-newest"
        {
            return Err(FAILURE);
        }
        let empty = check("empty")?;
        if empty["found"] != true
            || empty["activity"]
                != json!({"entries":[],"page":{"hasMore":false,"nextCursor":null,"totalCount":0}})
        {
            return Err(FAILURE);
        }
        let absent = json!({
            "contractVersion":1,"fixtureOnly":true,"readOnly":true,"found":false,
            "reason":"session_unavailable",
        });
        if check("unavailable")? != absent || check("not-present")? != absent {
            return Err(FAILURE);
        }
        Ok(())
    }

    fn verify_variant(root: &Path, owner: &str) -> Result<()> {
        for (task, status, label, tone) in [
            ("selected", "stale", "Out of date; recheck", "warn"),
            ("empty", "not_recorded", "Not recorded", "neutral"),
        ] {
            let observed = history_validation::preview(
                root,
                &json!({"workspace":WORKSPACE,"principalFingerprint":owner,"taskId":task}),
            )
            .map_err(|_| FAILURE)?;
            if observed
                != json!({
                    "contractVersion":1,"fixtureOnly":true,"found":true,
                    "freshnessVerified":false,"readOnly":true,
                    "recordedValidation":{"status":status,"label":label,"tone":tone},
                })
            {
                return Err(FAILURE);
            }
        }
        Ok(())
    }

    fn run(root: &Path, sample: Sample) -> Result<()> {
        let identity = owned(root)?;
        names(root, None)?;
        // Exclusive deterministic staging arbitrates concurrent callers.
        let stage = Builder::new()
            .prefix(STAGE)
            .rand_bytes(0)
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(root)
            .map_err(|_| SCOPE)?;
        let file = Builder::new()
            .prefix(SOURCE)
            .rand_bytes(0)
            .permissions(Permissions::from_mode(0o600))
            .tempfile_in(stage.path())
            .map_err(|_| FAILURE)?;
        let owner = fingerprint("local:trusted");
        seed(file.path(), &owner, sample)?;
        names(stage.path(), Some(SOURCE))?;
        let attributes = file.as_file().metadata().map_err(|_| FAILURE)?;
        if !attributes.is_file()
            || attributes.uid() != identity.2
            || attributes.nlink() != 1
            || attributes.mode() & 0o7777 != 0o600
            || !(100..=MAX).contains(&attributes.len())
        {
            return Err(FAILURE);
        }
        verify(stage.path(), &owner)?;
        if sample == Sample::RecordedValidation {
            verify_variant(stage.path(), &owner)?;
        }
        names(stage.path(), Some(SOURCE))?;
        file.as_file().sync_all().map_err(|_| FAILURE)?;
        if owned(root)? != identity {
            return Err(SCOPE);
        }
        names(root, Some(STAGE))?;
        let output = root.join(SOURCE);
        let installed = file.persist_noclobber(&output).map_err(|error| {
            if error.error.kind() == io::ErrorKind::AlreadyExists {
                SCOPE
            } else {
                FAILURE
            }
        })?;
        stage.close().map_err(|_| FAILURE)?;
        if owned(root)? != identity {
            return Err(SCOPE);
        }
        names(root, Some(SOURCE))?;
        let expected = installed.metadata().map_err(|_| FAILURE)?;
        let actual = fs::symlink_metadata(&output).map_err(|_| FAILURE)?;
        if (expected.dev(), expected.ino()) != (actual.dev(), actual.ino()) || actual.nlink() != 1 {
            return Err(FAILURE);
        }
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
            .open(root)
            .map_err(|_| FAILURE)?;
        let m = dir.metadata().map_err(|_| FAILURE)?;
        if (m.dev(), m.ino(), m.uid()) != identity {
            return Err(SCOPE);
        }
        dir.sync_all().map_err(|_| FAILURE)?;
        Ok(())
    }

    pub(super) fn main() {
        let mut args = env::args_os().skip(1);
        let mode = args.next().filter(|_| args.next().is_none());
        let sample = match mode.as_deref().and_then(std::ffi::OsStr::to_str) {
            Some("seed") => Sample::Legacy,
            Some("seed-validation") => Sample::RecordedValidation,
            _ => {
                eprintln!("explicit_synthetic_history_session_seed_required");
                std::process::exit(2);
            }
        };
        match env::current_dir()
            .map_err(|_| SCOPE)
            .and_then(|root| run(&root, sample))
        {
            Ok(()) => println!("{READY}"),
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
    }
}

#[cfg(unix)]
fn main() {
    fixture::main();
}

#[cfg(not(unix))]
fn main() {
    eprintln!("synthetic_history_session_seed_unavailable");
    std::process::exit(2);
}
