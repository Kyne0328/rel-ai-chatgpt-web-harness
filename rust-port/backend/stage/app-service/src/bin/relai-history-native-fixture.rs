//! Owned synthetic History Check helper, never a restore/import tool.
#[cfg(unix)]
#[path = "../history_preflight.rs"]
mod history_preflight;

#[cfg(unix)]
mod offline {
    use super::history_preflight;
    use rusqlite::{Connection, OpenFlags};
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use std::{
        env, fs,
        fs::{Metadata, OpenOptions},
        io::Read,
        os::unix::fs::{MetadataExt, OpenOptionsExt},
        path::Path,
    };

    const BASE_DDL: &str = include_str!("../history_sql/native_fixture_extension_5.sql");
    const FINAL_DDL: &str = include_str!("../history_sql/extension_6.sql");
    const NAME: &str = "source.sqlite";
    const PREFIX: &str = "relai-native-history-fixture-";
    const MAX_SNAPSHOT: u64 = 512 * 1024;
    const FAILED: &str = "synthetic_history_check_unavailable";
    type Result<T> = std::result::Result<T, &'static str>;

    #[derive(Clone, Copy)]
    enum Preset {
        Ready,
        Pending,
        Future,
        Contradiction,
    }

    impl Preset {
        fn name(self) -> &'static str {
            match self {
                Self::Ready => "ready",
                Self::Pending => "pending",
                Self::Future => "future",
                Self::Contradiction => "contradiction",
            }
        }

        fn extension(self) -> u8 {
            match self {
                Self::Ready | Self::Contradiction => 6,
                Self::Pending => 5,
                Self::Future => 99,
            }
        }

        fn observed(self) -> Value {
            let (catalog, assessment, reason) = match self {
                Self::Ready => ("extension6_fixture", "ready", "supported_closed_snapshot"),
                Self::Pending => (
                    "extension5_fixture",
                    "not_final",
                    "known_extension_upgrade_pending",
                ),
                Self::Future => ("extension5_fixture", "refused", "future_extension_schema"),
                Self::Contradiction => (
                    "extension5_fixture",
                    "refused",
                    "marker_catalog_contradiction",
                ),
            };
            json!({
                "fixtureOnly": true,
                "readOnly": true,
                "catalog": catalog,
                "schemaVersion": 2,
                "extensionSchemaVersion": self.extension(),
                "assessment": assessment,
                "reason": reason,
                "historyReadable": matches!(self, Self::Ready),
            })
        }

        fn receipt(self, checked: Value) -> Result<String> {
            if checked != self.observed() {
                return Err(FAILED);
            }
            // Project only the fixed expected fields. Never pass through errors, paths or rows.
            Ok(json!({
                "contractVersion": 1,
                "fixtureOnly": true,
                "readOnly": true,
                "sourceUnchanged": true,
                "preset": self.name(),
                "assessment": checked["assessment"],
                "reason": checked["reason"],
                "schemaVersion": 2,
                "extensionSchemaVersion": self.extension(),
                "historyReadable": checked["historyReadable"],
            })
            .to_string())
        }
    }

    fn matches_root(root: &Path) -> Result<Metadata> {
        let tmp = Path::new("/tmp").canonicalize().map_err(|_| FAILED)?;
        let meta = fs::symlink_metadata(root).map_err(|_| FAILED)?;
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        if root.parent() != Some(&tmp)
            || !root
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_prefix(PREFIX))
                .is_some_and(|suffix| {
                    !suffix.is_empty()
                        && suffix.len() < 96
                        && suffix
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
                })
            || root.canonicalize().map_err(|_| FAILED)? != root
            || !meta.is_dir()
            || meta.uid() != uid
            || meta.mode() & 0o7777 != 0o700
        {
            return Err("fresh_private_history_fixture_required");
        }
        Ok(meta)
    }

    fn expected_members(root: &Path, has_source: bool) -> Result<()> {
        let mut entries = root.read_dir().map_err(|_| FAILED)?;
        if has_source
            && entries
                .next()
                .and_then(|e| e.ok())
                .is_none_or(|e| e.file_name() != NAME)
        {
            return Err(FAILED);
        }
        if entries.next().is_some() {
            return Err("fresh_private_history_fixture_required");
        }
        Ok(())
    }

    fn identity(m: &Metadata) -> (u64, u64, u32, u32) {
        (m.dev(), m.ino(), m.uid(), m.mode())
    }

    fn init(path: &Path, preset: Preset) -> Result<()> {
        // The caller already reserved a fresh empty file with O_EXCL and 0600.
        let mut db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(|_| FAILED)?;
        let tx = db.transaction().map_err(|_| FAILED)?;
        tx.execute_batch(BASE_DDL).map_err(|_| FAILED)?;
        tx.execute(
            "INSERT INTO task_history VALUES(?1,?2,?3)",
            (
                "synthetic-native-history-private-row",
                10_000u64,
                r#"{"workspace":"synthetic-scope-not-for-display","events":[{"id":"synthetic-event-not-for-display"}]}"#,
            ),
        )
        .map_err(|_| FAILED)?;
        if matches!(preset, Preset::Ready) {
            tx.execute_batch(FINAL_DDL).map_err(|_| FAILED)?;
        }
        tx.execute(
            "INSERT INTO state_meta VALUES('schema_version','2'),('extension_schema_version',?1)",
            [preset.extension().to_string()],
        )
        .map_err(|_| FAILED)?;
        tx.commit().map_err(|_| FAILED)?;
        db.close().map_err(|_| FAILED)?;
        Ok(())
    }

    fn digest(path: &Path, original: &Metadata) -> Result<[u8; 32]> {
        let mut f = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .map_err(|_| FAILED)?;
        let meta = f.metadata().map_err(|_| FAILED)?;
        if identity(&meta) != identity(original)
            || !meta.is_file()
            || meta.nlink() != 1
            || meta.len() > MAX_SNAPSHOT
        {
            return Err(FAILED);
        }
        let mut bytes = Vec::new();
        (&mut f)
            .take(MAX_SNAPSHOT + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| FAILED)?;
        if bytes.len() as u64 != meta.len() {
            return Err(FAILED);
        }
        Ok(Sha256::digest(bytes).into())
    }

    fn run(preset: Preset) -> Result<String> {
        let root = env::current_dir().map_err(|_| FAILED)?;
        let cwd = matches_root(&root)?;
        expected_members(&root, false)?;
        let path = root.join(NAME);
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)
            .map_err(|_| FAILED)?;
        let original = file.metadata().map_err(|_| FAILED)?;
        drop(file);

        let result = (|| {
            init(&path, preset)?;
            expected_members(&root, true)?;
            let before = digest(&path, &original)?;
            let checked = history_preflight::preflight(&root).map_err(|_| FAILED)?;
            expected_members(&root, true)?;
            if digest(&path, &original)? != before {
                return Err(FAILED);
            }
            preset.receipt(checked)
        })();

        // Report success only after cleanup; on other failures clean only our inode.
        // The desktop also owns the temp directory and can reap it if cancelled.
        let now = matches_root(&root)?;
        let file = fs::symlink_metadata(&path).map_err(|_| FAILED)?;
        if identity(&cwd) != identity(&now) || identity(&file) != identity(&original) {
            return Err(FAILED);
        }
        fs::remove_file(path).map_err(|_| FAILED)?;
        result.and_then(|out| {
            expected_members(&root, false)?;
            Ok(out)
        })
    }

    pub(super) fn main() {
        let mut args = env::args_os().skip(1);
        let preset = match (args.next().as_deref().and_then(|v| v.to_str()), args.next()) {
            (Some("ready"), None) => Preset::Ready,
            (Some("pending"), None) => Preset::Pending,
            (Some("future"), None) => Preset::Future,
            (Some("contradiction"), None) => Preset::Contradiction,
            _ => {
                eprintln!("explicit_history_fixture_preset_required");
                std::process::exit(2);
            }
        };
        match run(preset) {
            Ok(out) => println!("{out}"),
            Err(reason) => {
                eprintln!("{reason}");
                std::process::exit(1);
            }
        }
    }
}

#[cfg(unix)]
fn main() {
    offline::main();
}

#[cfg(not(unix))]
fn main() {
    eprintln!("synthetic_history_check_unavailable");
    std::process::exit(2);
}
