//! Durable onboarding state for explicit, private migration fixtures on Unix.
//! No implicit home directory, credential lookup or live profile migration.
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const LIMIT: usize = 1024 * 1024;
const MAIN: &str = "onboarding.json";
const BACKUP: &str = "onboarding.json.bak";

pub struct Store {
    pub(crate) root: PathBuf,
}

/// A file-description lock must end at the transaction boundary, not only on
/// last close: a concurrently forked child may still have its inherited fd
/// before CLOEXEC runs. Never unlock the parent's transaction from a forked child.
pub(crate) struct StateLock {
    file: File,
    owner: u32,
}
impl Drop for StateLock {
    fn drop(&mut self) {
        if self.owner == std::process::id() {
            while matches!(self.file.unlock(), Err(e) if e.kind() == io::ErrorKind::Interrupted) {}
        }
    }
}

pub(crate) enum Slot {
    Missing,
    Invalid(Vec<u8>),
    Valid(Value, Vec<u8>),
}

/// Decode the already admitted descriptor, so the setup startup fast path
/// can retain its identity without creating another reader or JSON parser.
pub(crate) fn decode_open_slot(file: &mut File) -> io::Result<Slot> {
    let mut bytes = Vec::new();
    file.take((LIMIT + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > LIMIT {
        return Err(io::Error::other("State exceeds the fixture size limit."));
    }
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(value) if value.is_object() => Ok(Slot::Valid(value, bytes)),
        _ => Ok(Slot::Invalid(bytes)),
    }
}

fn euid() -> u32 {
    // SAFETY: geteuid takes no arguments and has no memory preconditions.
    unsafe { libc::geteuid() }
}

fn private_file_options() -> OpenOptions {
    let mut opts = OpenOptions::new();
    opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .mode(0o600);
    opts
}

fn require_private_regular(file: &File) -> io::Result<fs::Metadata> {
    let meta = file.metadata()?;
    if !meta.is_file() || meta.mode() & 0o077 != 0 || meta.uid() != euid() || meta.nlink() != 1 {
        return Err(io::Error::other(
            "Expected a private, singly linked state file.",
        ));
    }
    Ok(meta)
}

impl Store {
    pub fn open(root: &Path) -> io::Result<Self> {
        if !root.is_absolute() {
            return Err(io::Error::other(
                "An explicit absolute fixture directory is required.",
            ));
        }
        let canonical = fs::canonicalize(root)?;
        let meta = fs::symlink_metadata(root)?;
        if canonical != root || !meta.is_dir() || meta.mode() & 0o077 != 0 || meta.uid() != euid() {
            return Err(io::Error::other(
                "Expected a private, canonical fixture directory.",
            ));
        }
        Ok(Self { root: canonical })
    }

    pub(crate) fn lock(&self) -> io::Result<StateLock> {
        let file = private_file_options()
            .create(true)
            .read(true)
            .write(true)
            .open(self.root.join(".rust-onboarding.lock"))?;
        require_private_regular(&file)?;
        match file.try_lock() {
            Ok(()) => Ok(StateLock {
                file,
                owner: std::process::id(),
            }),
            Err(std::fs::TryLockError::WouldBlock) => Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Fixture state is busy.",
            )),
            Err(std::fs::TryLockError::Error(e)) => Err(e),
        }
    }

    pub(crate) fn open_slot(&self, name: &str) -> io::Result<Option<(File, fs::Metadata)>> {
        let file = match private_file_options().read(true).open(self.root.join(name)) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let metadata = require_private_regular(&file)?;
        Ok(Some((file, metadata)))
    }

    pub(crate) fn read_slot(&self, name: &str) -> io::Result<Slot> {
        match self.open_slot(name)? {
            Some((mut file, _)) => decode_open_slot(&mut file),
            None => Ok(Slot::Missing),
        }
    }

    pub(crate) fn publish(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let mut draft = tempfile::NamedTempFile::new_in(&self.root)?;
        require_private_regular(draft.as_file())?;
        draft.write_all(bytes)?;
        draft.as_file().sync_all()?;
        draft
            .persist(self.root.join(name))
            .map_err(|err| err.error)?;
        File::open(&self.root)?.sync_all()
    }

    fn read_onboarding_locked(&self, restore_backup: bool) -> io::Result<Option<Value>> {
        match self.read_slot(MAIN)? {
            Slot::Valid(value, _) => Ok(Some(value)),
            // Match 1.3.0: a missing primary does not consult the backup.
            Slot::Missing => Ok(None),
            Slot::Invalid(_) => match self.read_slot(BACKUP)? {
                Slot::Valid(value, bytes) => {
                    if restore_backup {
                        self.publish(MAIN, &bytes)?;
                    }
                    Ok(Some(value))
                }
                Slot::Missing | Slot::Invalid(_) => Ok(None),
            },
        }
    }

    pub fn read(&self, restore_backup: bool) -> io::Result<Option<Value>> {
        let _lock = self.lock()?;
        self.read_onboarding_locked(restore_backup)
    }

    pub fn write(&self, value: &Value) -> io::Result<()> {
        let _lock = self.lock()?;
        self.write_onboarding_locked(value)
    }

    fn write_onboarding_locked(&self, value: &Value) -> io::Result<()> {
        if !value.is_object() {
            return Err(io::Error::other("Onboarding state must be a JSON object."));
        }
        let bytes = bounded_json(value)?;
        match (self.read_slot(MAIN)?, self.read_slot(BACKUP)?) {
            (Slot::Valid(_, previous), _) => self.publish(BACKUP, &previous)?,
            (Slot::Invalid(_), Slot::Valid(..)) | (Slot::Missing, _) => (),
            (Slot::Invalid(_), _) => {
                return Err(io::Error::other(
                    "Refusing to replace invalid onboarding state without a valid backup.",
                ));
            }
        }
        self.publish(MAIN, &bytes)
    }

    /// Match the desktop wizard's handoff marker. This replaces rather than
    /// merges previous onboarding data, and does not provision config/tunnels.
    pub fn desktop_handoff(&self) -> io::Result<Value> {
        let _lock = self.lock()?;
        let value = json!({
            "completed": false, "skipped": false, "source": "desktop-setup",
            "handoffPending": true, "updatedAt": iso_now()?,
        });
        self.write_onboarding_locked(&value)?;
        Ok(value)
    }

    /// Match completeDashboardOnboarding's storage effects only. There is no
    /// HTTP route, UI or change to service authorization in this fixture.
    pub fn finish_setup(&self, payload: &Value) -> io::Result<Value> {
        if !payload.is_object() {
            return Err(io::Error::other(
                "Onboarding payload must be a JSON object.",
            ));
        }
        let _lock = self.lock()?;
        self.load_config_locked(true)?;
        let mut value = self
            .read_onboarding_locked(true)?
            .unwrap_or_else(|| json!({}));
        value["completed"] = json!(crate::config::truthy(&payload["completed"]));
        value["skipped"] = json!(crate::config::truthy(&payload["skipped"]));
        value["source"] = json!(js_string(&payload["source"]));
        value["handoffPending"] = json!(payload["handoffPending"] == true);
        value["updatedAt"] = json!(iso_now()?);
        self.write_onboarding_locked(&value)?;
        Ok(json!({"ok":true}))
    }

    /// Explicit fixture equivalent of getOnboardingStatus. Missing/malformed
    /// config cannot establish setup; do not start a service or open a workspace.
    pub fn existing_setup_status(&self) -> io::Result<Value> {
        let _lock = self.lock()?;
        if let Some(existing) = self.read_onboarding_locked(true)? {
            return Ok(status(Some(&existing)));
        }
        let Some(config) = self.load_config_locked(false).ok().flatten() else {
            return Ok(status(None));
        };
        let count = config["workspaces"].as_object().map_or(0, |map| map.len());
        if count == 0 {
            return Ok(status(None));
        }
        let inferred = json!({
            "completed": true, "skipped": false, "migrated": true,
            "workspaceCount": count, "updatedAt": iso_now()?
        });
        self.write_onboarding_locked(&inferred)?;
        Ok(status(Some(&inferred)))
    }
}

pub(crate) fn bounded_json(value: &Value) -> io::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    if bytes.len() > LIMIT {
        return Err(io::Error::other("State exceeds the fixture size limit."));
    }
    Ok(bytes)
}

pub(crate) fn epoch_millis() -> io::Result<u64> {
    use std::time::{SystemTime, UNIX_EPOCH};
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_millis();
    u64::try_from(ms).map_err(io::Error::other)
}

pub(crate) fn iso_now() -> io::Result<String> {
    let millis = epoch_millis()?;
    let sec = libc::time_t::try_from(millis / 1000).map_err(io::Error::other)?;
    let mut out = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: gmtime_r receives valid input and writes out only on success.
    let tm = unsafe {
        if libc::gmtime_r(&sec, out.as_mut_ptr()).is_null() {
            return Err(io::Error::other("UTC timestamp unavailable."));
        }
        out.assume_init()
    };
    Ok(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec,
        millis % 1000
    ))
}

fn js_string(value: &Value) -> String {
    if crate::config::truthy(value) {
        crate::config::string(value)
    } else {
        String::new()
    }
}

pub fn status(state: Option<&Value>) -> Value {
    let state = state.unwrap_or(&Value::Null);
    let completed = state["completed"] == true;
    let skipped = state["skipped"] == true;
    json!({
        "completed":completed, "skipped":skipped, "migrated":state["migrated"] == true,
        "source":js_string(&state["source"]), "handoffPending":state["handoffPending"] == true,
        "needsOnboarding":!completed && !skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn inherited_description_does_not_pin_finished_state_transaction() {
        use std::process::{Command, Stdio};
        let folder = tempfile::Builder::new()
            .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .tempdir()
            .unwrap();
        let store = Store::open(folder.path()).unwrap();
        let guard = store.lock().unwrap();
        // Deterministically hold the same open file description in a real child.
        // Using an intentional dup across exec makes the fork-to-exec window
        // reproducible. cat gets no input and never writes to its inherited fd.
        let mut child = Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::from(guard.file.try_clone().unwrap()))
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        assert!(child.try_wait().unwrap().is_none());
        let while_owned = store.write(&json!({"completed":true}));
        drop(guard);
        let after_release = store.write(&json!({"completed":true}));
        drop(child.stdin.take());
        assert!(child.wait().unwrap().success());
        assert_eq!(while_owned.unwrap_err().kind(), io::ErrorKind::WouldBlock);
        assert!(
            after_release.is_ok(),
            "inherited fd pinned a completed transaction: {after_release:?}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn independent_process_lock_refuses_rotation_until_owner_releases() {
        use std::{
            io::{BufRead, BufReader},
            process::{Command, Stdio},
        };
        const CHILD: &str = "RELAI_UNIT_TEST_INDEPENDENT_LOCK_OWNER";
        const READY: &str = "private fixture lock held";
        if let Some(root) = std::env::var_os(CHILD) {
            let store = Store::open(root.as_ref()).unwrap();
            let _guard = store.lock().unwrap();
            println!("{READY}");
            std::io::stdout().flush().unwrap();
            std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink()).unwrap();
            return;
        }
        let folder = tempfile::Builder::new()
            .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .tempdir()
            .unwrap();
        let store = Store::open(folder.path()).unwrap();
        store.write(&json!({"completed":true})).unwrap();
        // Re-enter this one test in a separate executable image. It opens the
        // path itself, not a copied fd. EOF from the parent releases its lock.
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "onboarding::tests::independent_process_lock_refuses_rotation_until_owner_releases",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD, folder.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        let ready = loop {
            line.clear();
            if reader.read_line(&mut line).unwrap() == 0 {
                break false;
            }
            if line.contains(READY) {
                break true;
            }
        };
        let denied = store.write(&json!({"skipped":true}));
        let backup_before_release = folder.path().join(BACKUP).exists();
        drop(child.stdin.take());
        assert!(child.wait().unwrap().success() && ready);
        assert_eq!(denied.unwrap_err().kind(), io::ErrorKind::WouldBlock);
        assert!(!backup_before_release);
        store.write(&json!({"skipped":true})).unwrap();
        assert!(
            matches!(store.read_slot(BACKUP).unwrap(),Slot::Valid(value,_) if value["completed"]==true)
        );
    }

    #[test]
    fn competing_writer_never_rotates_backup_until_lock_released() {
        let folder = tempfile::Builder::new()
            .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .tempdir()
            .unwrap();
        let store = Store::open(folder.path()).unwrap();
        store.write(&json!({"completed":true})).unwrap();
        let lock = store.lock().unwrap();
        assert_eq!(
            store.write(&json!({"skipped":true})).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert!(!folder.path().join(BACKUP).exists());
        drop(lock);
        store.write(&json!({"skipped":true})).unwrap();
        assert_eq!(store.read(false).unwrap(), Some(json!({"skipped":true})));
        assert!(
            matches!(store.read_slot(BACKUP).unwrap(), Slot::Valid(value, _) if value["completed"] == true)
        );
    }
}
