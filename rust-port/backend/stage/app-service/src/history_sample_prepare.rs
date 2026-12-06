//! Prepare one compiled-in, synthetic legacy v3 sample, not a legacy importer.
//! The caller must own a fresh disposable directory; no source path is accepted.
use crate::{history_events::HistoryReader, history_upgrade};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, Metadata, OpenOptions, Permissions},
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};
use tempfile::{Builder, TempDir};

pub type Fault = &'static str;
const ROOT: &str = "relai-native-history-prepare-";
const STAGE: &str = ".history-sample-prepare";
const OUTPUT: &str = "source.sqlite";
const UPGRADED: &str = "upgraded.sqlite";
const FIXTURE: &str = include_str!("history_sql/legacy-v3-sample.json");
const EXTENSION_5: &str = include_str!("history_sql/native_fixture_extension_5.sql");
const SCOPE: Fault = "fresh_private_history_prepare_fixture_required";
const FAILED: Fault = "synthetic_history_sample_prepare_failed";
const UNSUPPORTED: Fault = "unsupported_legacy_history_sample";
const WORKSPACE: &str = "sample";
const WORK: &str = "sample-legacy-work";
const OWNER: &str = "nsMYmGf1WwYQbcRZGYjCx9jITdsyjJwb4UqCGbWiZ5w";
const AT: &str = "2026-01-02T00:00:00.000Z";
const STAMP: i64 = 1_767_312_000_000;
const EXISTING_EVENT: &str = "synthetic-known-operation";

enum Occurrence {
    Unkeyed,
    AlreadyKeyed,
}

struct LegacyEvent<'a> {
    summary: &'a str,
    occurrence: Occurrence,
}

struct LegacySample<'a> {
    summary: &'a str,
    events: [LegacyEvent<'a>; 3],
}

fn keys(value: &Value, exact: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|o| o.len() == exact.len() && exact.iter().all(|k| o.contains_key(*k)))
}

fn display(value: &Value) -> Result<&str, Fault> {
    value
        .as_str()
        .filter(|s| {
            (1..=64).contains(&s.len())
                && s.trim() == *s
                && !s.contains("  ")
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'.'))
        })
        .ok_or(UNSUPPORTED)
}

impl<'a> LegacySample<'a> {
    fn parse(raw: &'a Value) -> Result<Self, Fault> {
        if !keys(
            raw,
            &[
                "events",
                "id",
                "principalFingerprint",
                "sessionId",
                "status",
                "summary",
                "taskId",
                "updatedAt",
                "version",
                "workspace",
            ],
        ) || raw["version"] != 3
            || raw["workspace"] != WORKSPACE
            || raw["principalFingerprint"] != OWNER
            || raw["id"] != WORK
            || raw["taskId"] != WORK
            || raw["sessionId"] != WORK
            || raw["status"] != "completed"
            || raw["updatedAt"] != AT
        {
            return Err(UNSUPPORTED);
        }
        let [first, second, named] = raw["events"].as_array().ok_or(UNSUPPORTED)?.as_slice() else {
            return Err(UNSUPPORTED);
        };
        if !keys(first, &["summary", "timestamp"])
            || first != second
            || !keys(named, &["summary", "timestamp", "operationId"])
            || named["operationId"] != EXISTING_EVENT
            || first["timestamp"] != AT
            || named["timestamp"] != AT
        {
            return Err(UNSUPPORTED);
        }
        Ok(Self {
            summary: display(&raw["summary"])?,
            events: [
                LegacyEvent {
                    summary: display(&first["summary"])?,
                    occurrence: Occurrence::Unkeyed,
                },
                LegacyEvent {
                    summary: display(&second["summary"])?,
                    occurrence: Occurrence::Unkeyed,
                },
                LegacyEvent {
                    summary: display(&named["summary"])?,
                    occurrence: Occurrence::AlreadyKeyed,
                },
            ],
        })
    }

    fn current(self) -> Value {
        let source = format!("task-history:{WORKSPACE}:{WORK}");
        let events: Vec<_> = self
            .events
            .into_iter()
            .enumerate()
            .map(|(index, event)| {
                let mut current = json!({"metadata":{},"summary":event.summary,"timestamp":AT});
                match event.occurrence {
                    Occurrence::AlreadyKeyed => {
                        current["eventId"] = json!(EXISTING_EVENT);
                        current["operationId"] = json!(EXISTING_EVENT);
                    }
                    Occurrence::Unkeyed => {
                        // 1.3.0 hashes sorted JSON after adding empty sanitized
                        // metadata; occurrence position disambiguates identical
                        // event content. The embedded keys are ASCII, as is
                        // the entire bounded fixture data domain.
                        let occurrence = format!("{index}:{}", digest(&current));
                        current["eventId"] =
                            json!(format!("import_{}", digest(&json!([source, occurrence]))));
                        current["eventIdentitySource"] = json!(source);
                        current["eventIdentityOccurrence"] = json!(occurrence);
                    }
                }
                current
            })
            .collect();
        json!({
            "version":3,"id":WORK,"taskId":WORK,"sessionId":WORK,
            "workspace":WORKSPACE,"principalFingerprint":OWNER,
            "status":"completed","updatedAt":AT,"summary":self.summary,"resultSummary":self.summary,
            "progress":{"mode":"complete","percentage":100,"label":"Complete"},"events":events,
        })
    }
}

fn digest(value: &Value) -> String {
    format!("{:x}", Sha256::digest(value.to_string().as_bytes()))
}

fn root_identity(root: &Path) -> Result<(u64, u64, u32), Fault> {
    let parent = Path::new("/tmp").canonicalize().map_err(|_| SCOPE)?;
    if root.parent() != Some(parent.as_path())
        || !root
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix(ROOT))
            .is_some_and(|suffix| {
                (6..=96).contains(&suffix.len())
                    && suffix
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
    {
        return Err(SCOPE);
    }
    let m = fs::symlink_metadata(root).map_err(|_| SCOPE)?;
    // SAFETY: geteuid takes no arguments.
    let owner = unsafe { libc::geteuid() };
    if !m.is_dir()
        || m.uid() != owner
        || m.mode() & 0o7777 != 0o700
        || root.canonicalize().map_err(|_| SCOPE)? != root
    {
        return Err(SCOPE);
    }
    Ok(identity(&m))
}

fn identity(m: &Metadata) -> (u64, u64, u32) {
    (m.dev(), m.ino(), m.uid())
}

fn expect_only(root: &Path, expected: Option<&str>) -> Result<(), Fault> {
    // This is solely an emptiness/publication check in the already-verified
    // owned directory. Never descend into entries or discover input files.
    let mut entries = fs::read_dir(root).map_err(|_| SCOPE)?;
    if let Some(name) = expected
        && entries
            .next()
            .transpose()
            .map_err(|_| SCOPE)?
            .is_none_or(|e| e.file_name() != name)
    {
        return Err(SCOPE);
    }
    if entries.next().is_some() {
        return Err(SCOPE);
    }
    Ok(())
}

fn seed_predecessor(path: &Path, normalized: &Value) -> Result<(), Fault> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|_| FAILED)?;
    let mut db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| FAILED)?;
    db.execute_batch("PRAGMA journal_mode=DELETE; PRAGMA max_page_count=128;")
        .map_err(|_| FAILED)?;
    let tx = db.transaction().map_err(|_| FAILED)?;
    tx.execute_batch(EXTENSION_5).map_err(|_| FAILED)?;
    tx.execute_batch(
        "INSERT INTO state_meta VALUES('schema_version','2'),('extension_schema_version','5');",
    )
    .map_err(|_| FAILED)?;
    tx.execute(
        "INSERT INTO task_history(id,updated_at_ms,payload) VALUES(?1,?2,?3)",
        (WORK, STAMP, normalized.to_string()),
    )
    .map_err(|_| FAILED)?;
    tx.commit().map_err(|_| FAILED)?;
    db.close().map_err(|_| FAILED)
}

fn prove_current(path: &Path, normalized: &Value) -> Result<(), Fault> {
    let db = HistoryReader::open_snapshot(path).map_err(|_| FAILED)?;
    let exact: (i64, String) = db
        .0
        .query_row(
            "SELECT updated_at_ms,payload FROM task_history WHERE id=? AND (SELECT count(*) FROM task_history)=1",
            [WORK],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| FAILED)?;
    if exact.0 != STAMP
        || serde_json::from_str::<Value>(&exact.1).map_err(|_| FAILED)? != *normalized
    {
        return Err(FAILED);
    }
    let tasks = db
        .task_page(WORKSPACE, OWNER, 4, None, Some(4096))
        .map_err(|_| FAILED)?;
    let one = tasks["tasks"]
        .as_array()
        .filter(|r| r.len() == 1)
        .ok_or(FAILED)?;
    if tasks["hasMore"] != false || one[0]["work_id"] != WORK || one[0]["status"] != "completed" {
        return Err(FAILED);
    }
    let activity = db
        .activity_page(WORKSPACE, OWNER, Some(WORK), 4, None, Some(4096))
        .map_err(|_| FAILED)?;
    let events = activity["entries"]
        .as_array()
        .filter(|r| r.len() == 3)
        .ok_or(FAILED)?;
    if activity["hasMore"] != false
        || events[0]["eventId"] != EXISTING_EVENT
        || events[1]["eventId"] == events[2]["eventId"]
        || events[1]["eventId"] != normalized["events"][1]["eventId"]
        || events[2]["eventId"] != normalized["events"][0]["eventId"]
    {
        return Err(FAILED);
    }
    Ok(())
}

struct Pending {
    stage: TempDir,
    root: (u64, u64, u32),
    expected: Metadata,
}

impl Pending {
    fn publish(self, root: &Path) -> Result<Value, Fault> {
        if root_identity(root)? != self.root {
            return Err(SCOPE);
        }
        expect_only(root, Some(STAGE))?;
        let source = self.stage.path().join(UPGRADED);
        let output = root.join(OUTPUT);
        let incoming = fs::symlink_metadata(&source).map_err(|_| FAILED)?;
        if !same_ordinary_file(&incoming, &self.expected)
            || (incoming.ctime(), incoming.ctime_nsec())
                != (self.expected.ctime(), self.expected.ctime_nsec())
        {
            return Err(FAILED);
        }
        // Atomic no-replace, even if a competing claim appears after the check.
        fs::hard_link(&source, &output).map_err(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                SCOPE
            } else {
                FAILED
            }
        })?;
        self.stage.close().map_err(|_| FAILED)?;
        if root_identity(root)? != self.root {
            return Err(SCOPE);
        }
        expect_only(root, Some(OUTPUT))?;
        let m = fs::symlink_metadata(&output).map_err(|_| FAILED)?;
        // Publication adds and then drops a hard link, which changes ctime.
        if !same_ordinary_file(&m, &self.expected) {
            return Err(FAILED);
        }
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(root)
            .map_err(|_| FAILED)?;
        if identity(&dir.metadata().map_err(|_| FAILED)?) != self.root {
            return Err(FAILED);
        }
        dir.sync_all().map_err(|_| FAILED)?;
        Ok(json!({
            "contractVersion":1,"fixtureOnly":true,"prepared":true,"legacySessionVersion":3,
            "schemaVersion":2,"extensionSchemaVersion":6,"scopedTaskRows":1,"scopedActivityRows":3,
            "distinctOccurrencesPreserved":true,"existingIdentityPreserved":true,
            "standalone":true,"liveImportPerformed":false,
        }))
    }
}

fn same_ordinary_file(m: &Metadata, expected: &Metadata) -> bool {
    m.is_file()
        && identity(m) == identity(expected)
        && m.nlink() == 1
        && m.mode() & 0o7777 == 0o600
        && m.len() == expected.len()
        && (m.mtime(), m.mtime_nsec()) == (expected.mtime(), expected.mtime_nsec())
}

fn stage(root: &Path) -> Result<Pending, Fault> {
    let original = root_identity(root)?;
    expect_only(root, None)?;
    let raw: Value = serde_json::from_str(FIXTURE).map_err(|_| UNSUPPORTED)?;
    if serde_json::to_vec(&raw).map_err(|_| UNSUPPORTED)? != FIXTURE.trim_end().as_bytes() {
        return Err(UNSUPPORTED);
    }
    let normalized = LegacySample::parse(&raw)?.current();
    let pending = Builder::new()
        .prefix(STAGE)
        .rand_bytes(0)
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(root)
        .map_err(|_| SCOPE)?;
    let staged = pending.path();
    if root_identity(root)? != original {
        return Err(SCOPE);
    }
    expect_only(root, Some(STAGE))?;
    seed_predecessor(&staged.join(OUTPUT), &normalized)?;
    // Reuse the existing catalog-pinned read/copy/upgrade, no backup fallback.
    if history_upgrade::upgrade_closed_snapshot(staged, false).map_err(|_| FAILED)? {
        return Err(FAILED);
    }
    let upgraded = staged.join(UPGRADED);
    prove_current(&upgraded, &normalized)?;
    let output = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&upgraded)
        .map_err(|_| FAILED)?;
    let m = output.metadata().map_err(|_| FAILED)?;
    if !m.is_file()
        || m.uid() != original.2
        || m.mode() & 0o7777 != 0o600
        || m.nlink() != 1
        || !(100..=512 * 1024).contains(&m.len())
    {
        return Err(FAILED);
    }
    output.sync_all().map_err(|_| FAILED)?;
    Ok(Pending {
        stage: pending,
        root: original,
        expected: m,
    })
}

/// Convert the fixed synthetic sample and publish only into a fresh owned root.
pub fn prepare_sample(root: &Path) -> Result<Value, Fault> {
    stage(root)?.publish(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_other_versions_identities_and_extra_fields_before_staging() {
        let raw: Value = serde_json::from_str(FIXTURE).unwrap();
        for (key, value) in [
            ("version", json!(2)),
            ("taskId", json!("arbitrary-task")),
            ("principalFingerprint", json!("different-owner")),
            ("command", json!("ignored-external-field")),
        ] {
            let mut invalid = raw.clone();
            invalid[key] = value;
            assert!(matches!(LegacySample::parse(&invalid), Err(UNSUPPORTED)));
        }
        let mut invalid = raw;
        invalid["events"][1]["summary"] = json!("A different occurrence.");
        assert!(matches!(LegacySample::parse(&invalid), Err(UNSUPPORTED)));
    }

    #[test]
    fn a_competing_claim_is_not_removed_with_the_draft() {
        let root = Builder::new()
            .prefix(ROOT)
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(Path::new("/tmp").canonicalize().unwrap())
            .unwrap();
        let checked = stage(root.path()).unwrap();
        fs::write(root.path().join(OUTPUT), b"unrelated existing sample").unwrap();
        assert_eq!(checked.publish(root.path()), Err(SCOPE));
        assert_eq!(
            fs::read(root.path().join(OUTPUT)).unwrap(),
            b"unrelated existing sample"
        );
        expect_only(root.path(), Some(OUTPUT)).unwrap();
    }
}
