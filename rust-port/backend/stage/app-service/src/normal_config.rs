//! Normal Rel.AI 1.3.0 configuration location and durable local publication.
//! It never follows workspace, audit, or runtime state paths in the document.
use crate::{config, lexical_absolute, onboarding::epoch_millis};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    env,
    ffi::{CStr, CString, OsStr, OsString},
    fs::{self, File},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        },
    },
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const CONFIG_LIMIT: u64 = 16 * 1024 * 1024;
static DRAFT_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub mod dashboard_workspace;
mod doctor;
#[cfg(target_os = "linux")]
pub mod picked_directory;

/// A read-only, owned setup directory restricted to the admitted config's
/// own parent. Never follows the general config stateDir to another location.
#[cfg(target_os = "linux")]
pub struct SetupStatusDirectory {
    path: PathBuf,
    dir: File,
}

#[cfg(target_os = "linux")]
impl SetupStatusDirectory {
    pub fn read_current<T>(&self, read: impl FnOnce(&File) -> Option<T>) -> Option<T> {
        let still_current = || {
            let original = self.dir.metadata()?;
            let current = Directory::open(&self.path, false)?.0.metadata()?;
            Ok::<_, io::Error>(
                original.dev() == current.dev()
                    && original.ino() == current.ino()
                    && current.mode() & 0o077 == 0,
            )
        };
        if !still_current().ok()? {
            return None;
        }
        let observed = read(&self.dir)?;
        still_current().ok()?.then_some(observed)
    }
}

#[cfg(target_os = "linux")]
pub mod retained_scope;

#[cfg(target_os = "linux")]
mod owned_storage;
#[cfg(target_os = "linux")]
pub use owned_storage::{DiagnosticPreference, OwnedDefaultStorage};

#[derive(Clone)]
pub struct ConfigLocation {
    selected: PathBuf,
    absolute: PathBuf,
    home: PathBuf,
    cwd: PathBuf,
    state_override: Option<PathBuf>,
}

impl ConfigLocation {
    pub fn from_process() -> io::Result<Self> {
        let home =
            env::home_dir().ok_or_else(|| io::Error::other("Cannot determine home directory."))?;
        let cwd = env::current_dir()?;
        let config = env::var_os("REL_AI_MCP_CONFIG");
        let state = env::var_os("REL_AI_MCP_STATE_DIR");
        Self::from_parts(home, cwd, config, state)
    }

    fn from_parts(
        home: PathBuf,
        cwd: PathBuf,
        config: Option<OsString>,
        state: Option<OsString>,
    ) -> io::Result<Self> {
        let home = if home.is_absolute() {
            home
        } else {
            cwd.join(home)
        };
        let home = lexical_absolute(&home);
        let selected = config
            .filter(|raw| !raw.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".rel-ai-mcp/config.json"));
        // Override paths are literal, including a leading tilde. Relative
        // overrides are relative to the real current directory, not home.
        let absolute = if selected.is_absolute() {
            lexical_absolute(&selected)
        } else {
            lexical_absolute(&cwd.join(&selected))
        };
        if absolute.file_name().is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid config path.",
            ));
        }
        Ok(Self {
            selected,
            absolute,
            home,
            cwd,
            state_override: state.filter(|raw| !raw.is_empty()).map(PathBuf::from),
        })
    }

    pub fn config_path(&self) -> &Path {
        &self.selected
    }

    /// Mirrors stateLayout's separate state selection; this function does not
    /// open or create it. REL_AI_MCP_STATE_DIR never selects config.json.
    pub fn state_dir(&self, config: &Value) -> PathBuf {
        self.state_override.clone().unwrap_or_else(|| {
            config["stateDir"]
                .as_str()
                .filter(|raw| !raw.is_empty())
                .map_or_else(|| self.home.join(".rel-ai-mcp"), PathBuf::from)
        })
    }

    /// No create/recovery. Only normal managed Linux Dashboard startup uses
    /// this once with the already admitted config; other contexts stay unarmed.
    #[cfg(target_os = "linux")]
    pub fn setup_status_directory(&self, state_dir: &Path) -> Option<SetupStatusDirectory> {
        let path = self.absolute.parent()?;
        let state = if state_dir.is_absolute() {
            lexical_absolute(state_dir)
        } else {
            return None;
        };
        if state != path {
            return None;
        }
        let dir = self.directory(false).ok()?.0;
        if dir.metadata().ok()?.mode() & 0o077 != 0 {
            return None;
        }
        Some(SetupStatusDirectory {
            path: path.to_owned(),
            dir,
        })
    }

    pub fn init(&self) -> io::Result<Value> {
        let dir = self.directory(true)?;
        let _lock = Lock::take(&dir)?;
        let name = self.name()?;
        let default = self.normalize(&json!({}))?;
        if let Err(error) = dir.publish(&name, &encode(&default)?, false) {
            if error.kind() == io::ErrorKind::AlreadyExists {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("Config already exists: {}", self.selected.display()),
                ));
            }
            return Err(error);
        }
        Ok(default)
    }

    /// Released config-show and ordinary stdio startup. Recover a corrupt
    /// primary from a usable backup, but never promote a missing primary.
    pub fn read(&self) -> io::Result<Value> {
        self.load(false)
    }

    /// Released HTTP startup behavior, to be called after caller preflight.
    pub fn ensure(&self) -> io::Result<Value> {
        self.load(true)
    }

    /// Released `workspace add`: register the caller's explicit absolute path
    /// as metadata. It does not inspect a project or change the MCP resolver.
    pub fn workspace_add(&self, alias: &str, path: &str) -> io::Result<()> {
        if !Path::new(path).is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Workspace path must be absolute.",
            ));
        }
        self.edit_workspace_config(false, |base| {
            // The released CLI has no alias syntax check here. Its JS/Zod
            // record never persists an own __proto__ key; do not emulate a
            // prototype assignment or turn that no-op into a configured alias.
            if alias != "__proto__" {
                let workspaces = base["workspaces"].as_object_mut().expect("normalized map");
                workspaces.entry(alias).or_insert_with(|| json!({}))["path"] = json!(path);
            }
            Ok::<(), io::Error>(())
        })?;
        Ok(())
    }

    fn edit_workspace_config<E: From<io::Error>>(
        &self,
        require_existing: bool,
        apply: impl FnOnce(&mut Value) -> Result<(), E>,
    ) -> Result<Value, E> {
        self.edit_workspace_config_checked(require_existing, apply, || Ok(()))
    }

    fn edit_workspace_config_checked<E: From<io::Error>>(
        &self,
        require_existing: bool,
        apply: impl FnOnce(&mut Value) -> Result<(), E>,
        verify: impl Fn() -> io::Result<()>,
    ) -> Result<Value, E> {
        self.edit_workspace_config_with_gate(require_existing, apply, verify, || Ok(()))
    }

    fn edit_workspace_config_with_gate<E: From<io::Error>>(
        &self,
        require_existing: bool,
        apply: impl FnOnce(&mut Value) -> Result<(), E>,
        verify: impl Fn() -> io::Result<()>,
        admit_publication: impl FnOnce() -> io::Result<()>,
    ) -> Result<Value, E> {
        self.edit_workspace_config_witnessed(require_existing, apply, verify, admit_publication, || {}, || {})
    }

    fn edit_workspace_config_witnessed<E: From<io::Error>>(
        &self,
        require_existing: bool,
        apply: impl FnOnce(&mut Value) -> Result<(), E>,
        verify: impl Fn() -> io::Result<()>,
        admit_publication: impl FnOnce() -> io::Result<()>,
        primary_attempted: impl FnOnce(),
        primary_published: impl FnOnce(),
    ) -> Result<Value, E> {
        let gate = std::cell::RefCell::new(Some(admit_publication));
        let first_publish = || {
            let once = gate.borrow_mut().take();
            if let Some(run) = once { run()?; }
            Ok(())
        };
        let dir = self.directory(!require_existing)?;
        let _lock = Lock::take(&dir)?;
        let name = self.name()?;
        let backup = initial_suffix(&name, b".bak");
        let current = dir.read(&name)?;
        let mut recovered = None;
        let (mut base, previous) = match &current {
            Slot::Missing if require_existing => return Err(self.missing().into()),
            Slot::Missing => (self.normalize(&json!({}))?, None),
            Slot::Valid(original, value) => {
                let normalized = self.workspace_config(value)?;
                // readConfig migrates legacy data before writeConfig rotates
                // the backup. The final backup is the unedited migrated view.
                let previous = if legacy_version(value) {
                    Cow::Owned(encode(&normalized)?)
                } else {
                    Cow::Borrowed(original.bytes.as_slice())
                };
                (normalized, Some(previous))
            }
            Slot::Invalid(_) => {
                let Slot::Valid(snapshot, value) = dir.read(&backup)? else {
                    return Err(self.corrupt().into());
                };
                let normalized = self.workspace_config(&value)?;
                let previous = encode(&normalized)?;
                recovered = Some(snapshot);
                (normalized, Some(Cow::Owned(previous)))
            }
        };
        apply(&mut base)?;
        let normalized = self.normalize(&base)?;
        let final_bytes = encode(&normalized)?;
        verify()?;

        let original = match &current {
            Slot::Missing => {
                dir.publish_checked_observing_boundary(&name, &final_bytes, false, || {
                    verify()?;
                    first_publish()
                }, primary_attempted, primary_published)?;
                return Ok(normalized);
            }
            Slot::Valid(original, _) | Slot::Invalid(original) => original,
        };
        dir.validate_regular_if_exists(&backup)?;
        let check_primary = || {
            dir.check(&name, original)?;
            verify()?;
            first_publish()
        };
        let check_source = || {
            if let Some(snapshot) = &recovered {
                dir.check(&backup, snapshot)?;
            }
            check_primary()
        };
        if recovered.is_some() {
            let suffix = format!(".invalid-{}", epoch_millis()?);
            let archive = initial_suffix(&name, suffix.as_bytes());
            dir.publish_checked(&archive, &original.bytes, false, check_source)?;
        }
        // Serialize cooperating Rust updaters for the entire read/edit/commit
        // and recheck after fsync, immediately before publishing. An unrelated
        // process not using this lock is not part of that serialization.
        dir.publish_checked(
            &backup,
            previous.as_deref().expect("existing primary has backup"),
            true,
            check_source,
        )?;
        dir.publish_checked_observing_boundary(
            &name, &final_bytes, true, check_primary, primary_attempted, primary_published,
        )?;
        Ok(normalized)
    }

    fn workspace_config(&self, input: &Value) -> io::Result<Value> {
        let mut value = self.normalize(input)?;
        value["workspaces"]
            .as_object_mut()
            .expect("normalized map")
            .remove("__proto__");
        Ok(value)
    }

    fn name(&self) -> io::Result<CString> {
        c_name(self.absolute.file_name().expect("checked config leaf"))
    }

    fn directory(&self, create: bool) -> io::Result<Directory> {
        Directory::open(
            self.absolute.parent().expect("checked config parent"),
            create,
        )
    }

    fn normalize(&self, input: &Value) -> io::Result<Value> {
        config::normalize(input, &self.home, &self.cwd)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
    }

    fn missing(&self) -> io::Error {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "Rel.AI MCP config not found: {}. Run: npm run init-config",
                self.selected.display()
            ),
        )
    }

    fn corrupt(&self) -> io::Error {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Config file is corrupted or empty: {}. Fix or re-run: npm run init-config",
                self.selected.display()
            ),
        )
    }

    fn load(&self, ensure: bool) -> io::Result<Value> {
        let dir = self.directory(ensure).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                self.missing()
            } else {
                e
            }
        })?;
        let name = self.name()?;
        let current = dir.read(&name)?;
        match &current {
            Slot::Missing if !ensure => return Err(self.missing()),
            Slot::Valid(snapshot, value) if !legacy_version(value) => {
                // Nothing is written on an ordinary current-version load.
                let normalized = self.normalize(value)?;
                dir.check(&name, snapshot)?;
                return Ok(normalized);
            }
            _ => {}
        }
        let _lock = Lock::take(&dir)?;
        // Above was a read-only observation; mutation starts from a fresh
        // observation under the cooperating-directory lock.
        let backup = initial_suffix(&name, b".bak");
        match dir.read(&name)? {
            Slot::Missing if !ensure => Err(self.missing()),
            Slot::Missing => {
                let value = self.normalize(&json!({}))?;
                dir.publish(&name, &encode(&value)?, false)?;
                Ok(value)
            }
            Slot::Valid(snapshot, original) => {
                let value = self.normalize(&original)?;
                dir.check(&name, &snapshot)?;
                if legacy_version(&original) {
                    let payload = encode(&value)?;
                    dir.validate_regular_if_exists(&backup)?;
                    dir.publish(&backup, &snapshot.bytes, true)?;
                    dir.check(&name, &snapshot)?;
                    dir.publish(&name, &payload, true)?;
                }
                Ok(value)
            }
            Slot::Invalid(origin) => {
                let value = match dir.read(&backup)? {
                    Slot::Valid(snapshot, value) => {
                        dir.check(&backup, &snapshot)?;
                        self.normalize(&value)?
                    }
                    _ if ensure => self.normalize(&json!({}))?,
                    _ => return Err(self.corrupt()),
                };
                let payload = encode(&value)?;
                let suffix = format!(".invalid-{}", epoch_millis()?);
                let archive = initial_suffix(&name, suffix.as_bytes());
                dir.check(&name, &origin)?;
                // Preserve exact damaged bytes, never replacing an archive or
                // rotating damage into the last known readable backup.
                dir.publish(&archive, &origin.bytes, false)?;
                dir.check(&name, &origin)?;
                dir.publish(&name, &payload, true)?;
                Ok(value)
            }
        }
    }
}

fn legacy_version(value: &Value) -> bool {
    let Some(version) = value.get("version").filter(|v| config::truthy(v)) else {
        return true;
    };
    match version {
        Value::Number(n) => n.as_f64().is_some_and(|v| v < 7.),
        Value::Bool(true) => true,
        Value::String(_) | Value::Array(_) => {
            let text = config::string(version);
            let text = config::trim(&text);
            if text.is_empty() || text == "-Infinity" {
                return true;
            }
            let radix = match text.get(..2) {
                Some("0x" | "0X") => 16,
                Some("0o" | "0O") => 8,
                Some("0b" | "0B") => 2,
                _ => 0,
            };
            if radix != 0 {
                let digits = &text[2..];
                return !digits.is_empty()
                    && digits
                        .chars()
                        .try_fold(0., |n, v| {
                            v.to_digit(radix)
                                .map(|part| n * f64::from(radix) + f64::from(part))
                        })
                        .is_some_and(|n| n < 7.);
            }
            text.parse::<f64>().is_ok_and(|v| v.is_finite() && v < 7.)
        }
        _ => false,
    }
}

fn encode(value: &Value) -> io::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    if bytes.len() as u64 > CONFIG_LIMIT {
        return Err(state_too_large());
    }
    Ok(bytes)
}

fn state_too_large() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Configuration is too large.")
}

fn c_name(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Invalid config path."))
}

fn initial_suffix(name: &CStr, suffix: &[u8]) -> CString {
    let mut bytes = name.to_bytes().to_vec();
    bytes.extend_from_slice(suffix);
    CString::new(bytes).expect("already validated leaf plus fixed suffix")
}

fn flag_open(parent: &File, name: &CStr, flags: libc::c_int) -> io::Result<File> {
    // SAFETY: the directory fd remains open, name is NUL-terminated, and
    // openat receives a mode for both existing and newly created files.
    let raw = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
            0o600 as libc::c_uint,
        )
    };
    if raw < 0 {
        Err(io::Error::last_os_error())
    } else {
        // SAFETY: this successful openat returned a new owned fd.
        Ok(unsafe { File::from_raw_fd(raw) })
    }
}

fn owner() -> u32 {
    // SAFETY: geteuid takes no arguments and has no pointer preconditions.
    unsafe { libc::geteuid() }
}

fn own_regular(file: &File) -> io::Result<fs::Metadata> {
    let m = file.metadata()?;
    if m.is_file() && m.uid() == owner() && m.mode() & 0o022 == 0 && m.nlink() == 1 {
        Ok(m)
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Expected an owner-controlled, singly linked config file.",
        ))
    }
}

fn stamp(m: &fs::Metadata) -> (u64, u64, u64, i64, i64, i64, i64) {
    (
        m.dev(),
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    )
}

struct Snapshot {
    metadata: fs::Metadata,
    bytes: Vec<u8>,
}

enum Slot {
    Missing,
    Invalid(Snapshot),
    Valid(Snapshot, Value),
}

struct Directory(File);
impl Directory {
    fn open(path: &Path, create: bool) -> io::Result<Self> {
        let flags = libc::O_RDONLY | libc::O_DIRECTORY;
        let mut dir = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open("/")?;
        for component in path.components() {
            let Component::Normal(part) = component else {
                debug_assert!(matches!(component, Component::RootDir));
                continue;
            };
            let name = c_name(part)?;
            dir = match flag_open(&dir, &name, flags) {
                Err(e) if create && e.kind() == io::ErrorKind::NotFound => {
                    // SAFETY: this creates only one component under our open
                    // parent; opening it below still refuses redirects.
                    let result = unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o700) };
                    if result < 0 {
                        let error = io::Error::last_os_error();
                        if error.kind() != io::ErrorKind::AlreadyExists {
                            return Err(error);
                        }
                    }
                    flag_open(&dir, &name, flags)?
                }
                opened => opened?,
            };
        }
        let m = dir.metadata()?;
        if m.uid() != owner() || m.mode() & 0o022 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Config directory is not owner-controlled.",
            ));
        }
        Ok(Self(dir))
    }

    fn existing(&self, name: &CStr) -> io::Result<Option<(File, fs::Metadata)>> {
        match flag_open(&self.0, name, libc::O_RDONLY) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Ok(file) => {
                let m = own_regular(&file)?;
                Ok(Some((file, m)))
            }
            Err(e) => Err(e),
        }
    }

    fn validate_regular_if_exists(&self, name: &CStr) -> io::Result<()> {
        self.existing(name).map(|_| ())
    }

    fn read(&self, name: &CStr) -> io::Result<Slot> {
        let Some((mut file, metadata)) = self.existing(name)? else {
            return Ok(Slot::Missing);
        };
        if metadata.len() > CONFIG_LIMIT {
            return Err(state_too_large());
        }
        let mut bytes = Vec::new();
        (&mut file).take(CONFIG_LIMIT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > CONFIG_LIMIT {
            return Err(state_too_large());
        }
        let snapshot = Snapshot { metadata, bytes };
        if snapshot.metadata.len() != snapshot.bytes.len() as u64
            || stamp(&snapshot.metadata) != stamp(&own_regular(&file)?)
        {
            return Err(changed());
        }
        self.check(name, &snapshot)?;
        match serde_json::from_slice::<Value>(&snapshot.bytes) {
            Ok(value) if value.is_object() => Ok(Slot::Valid(snapshot, value)),
            _ => Ok(Slot::Invalid(snapshot)),
        }
    }

    fn check(&self, name: &CStr, expected: &Snapshot) -> io::Result<()> {
        let Some((_, found)) = self.existing(name)? else {
            return Err(changed());
        };
        if stamp(&found) != stamp(&expected.metadata) {
            return Err(changed());
        }
        Ok(())
    }

    fn publish(&self, name: &CStr, bytes: &[u8], replace: bool) -> io::Result<()> {
        self.publish_checked(name, bytes, replace, || Ok(()))
    }

    fn publish_checked(
        &self,
        name: &CStr,
        bytes: &[u8],
        replace: bool,
        check: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        self.publish_checked_observing(name, bytes, replace, check, || {})
    }

    fn publish_checked_observing(
        &self,
        name: &CStr,
        bytes: &[u8],
        replace: bool,
        check: impl FnOnce() -> io::Result<()>,
        did_publish: impl FnOnce(),
    ) -> io::Result<()> {
        self.publish_checked_observing_boundary(name, bytes, replace, check, || {}, did_publish)
    }

    fn publish_checked_observing_boundary(
        &self,
        name: &CStr,
        bytes: &[u8],
        replace: bool,
        check: impl FnOnce() -> io::Result<()>,
        will_attempt: impl FnOnce(),
        did_publish: impl FnOnce(),
    ) -> io::Result<()> {
        let (mut file, mut draft) = Draft::open(self)?;
        file.write_all(bytes)?;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        file.sync_all()?;
        check()?;
        let fd = self.0.as_raw_fd();
        // Distinguish refusing before the namespace syscall from an
        // attempted syscall whose eventual durable outcome may be unknown.
        will_attempt();
        // SAFETY: both paths are NUL-terminated single names in the same
        // retained directory. linkat gives exclusive creation without
        // following or overwriting a pre-existing target.
        let published = unsafe {
            if replace {
                libc::renameat(fd, draft.name.as_ptr(), fd, name.as_ptr())
            } else {
                libc::linkat(fd, draft.name.as_ptr(), fd, name.as_ptr(), 0)
            }
        };
        if published < 0 {
            return Err(io::Error::last_os_error());
        }
        if replace {
            draft.live = false;
        }
        // The entry is already visible, but cleanup or directory fsync
        // can still fail. Its observer is not a durable-success receipt.
        did_publish();
        if !replace {
            draft.remove()?;
        }
        self.0.sync_all()
    }
}

fn changed() -> io::Error {
    io::Error::other("Configuration changed while it was being read.")
}

struct Lock<'a>(&'a File);
impl<'a> Lock<'a> {
    fn take(dir: &'a Directory) -> io::Result<Self> {
        match dir.0.try_lock() {
            Ok(()) => Ok(Self(&dir.0)),
            Err(std::fs::TryLockError::WouldBlock) => Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Configuration is busy.",
            )),
            Err(std::fs::TryLockError::Error(error)) => Err(error),
        }
    }
}
impl Drop for Lock<'_> {
    fn drop(&mut self) {
        while matches!(self.0.unlock(), Err(e) if e.kind() == io::ErrorKind::Interrupted) {}
    }
}

struct Draft<'a> {
    dir: &'a Directory,
    name: CString,
    live: bool,
}
impl<'a> Draft<'a> {
    fn open(dir: &'a Directory) -> io::Result<(File, Self)> {
        for _ in 0..16 {
            let sequence = DRAFT_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let name = CString::new(format!(".relai-config-{}-{sequence}", std::process::id()))
                .expect("fixed draft basename");
            match flag_open(&dir.0, &name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL) {
                Ok(file) => {
                    return Ok((
                        file,
                        Self {
                            dir,
                            name,
                            live: true,
                        },
                    ));
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::other(
            "Could not reserve a draft configuration file.",
        ))
    }

    fn remove(&mut self) -> io::Result<()> {
        // SAFETY: the owned draft basename is scoped to the retained dir fd.
        if unsafe { libc::unlinkat(self.dir.0.as_raw_fd(), self.name.as_ptr(), 0) } < 0 {
            Err(io::Error::last_os_error())
        } else {
            self.live = false;
            Ok(())
        }
    }
}
impl Drop for Draft<'_> {
    fn drop(&mut self) {
        if self.live {
            let _ = self.remove();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_edit_refuses_a_held_writer_without_touching_primary_or_backup() {
        let root = tempfile::tempdir().unwrap();
        let normal = ConfigLocation::from_parts(
            root.path().into(),
            root.path().into(),
            Some("config.json".into()),
            None,
        )
        .unwrap();
        normal.init().unwrap();
        let file = root.path().join("config.json");
        let original = fs::read(&file).unwrap();
        let dir = normal.directory(false).unwrap();
        let lock = Lock::take(&dir).unwrap();
        let project = root.path().join("never-created-project");
        let absolute = project.to_str().unwrap();
        assert_eq!(
            normal.workspace_add("Owned", absolute).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(
            normal
                .workspace_add("Owned", "relative")
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(fs::read(&file).unwrap(), original);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
        drop(lock);

        normal.workspace_add("Owned", absolute).unwrap();
        assert_eq!(
            normal.read().unwrap()["workspaces"]["Owned"]["path"],
            absolute
        );
        assert_eq!(
            fs::read(root.path().join("config.json.bak")).unwrap(),
            original
        );
        assert!(!project.exists());
    }

    #[test]
    fn normal_startup_keeps_runtime_override_separate_and_restarts_from_ensured_settings() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let work = root.path().join("work");
        let runtime = root.path().join("unopened-state");
        fs::create_dir(&home).unwrap();
        fs::create_dir(&work).unwrap();
        let normal = ConfigLocation::from_parts(
            home.clone(),
            work.clone(),
            Some("".into()),
            Some(runtime.as_os_str().into()),
        )
        .unwrap();
        assert_eq!(normal.config_path(), home.join(".rel-ai-mcp/config.json"));
        assert_eq!(normal.read().unwrap_err().kind(), io::ErrorKind::NotFound);
        assert!(!home.join(".rel-ai-mcp").exists());
        let defaults = normal.ensure().unwrap();
        assert_eq!(defaults["stateDir"], json!(home.join(".rel-ai-mcp")));
        assert_eq!(normal.state_dir(&defaults), runtime);
        assert!(!runtime.exists());
        let second = ConfigLocation::from_parts(home, work.clone(), None, None).unwrap();
        assert_eq!(second.read().unwrap(), defaults);
        assert_eq!(
            fs::metadata(second.config_path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            fs::read_dir(second.config_path().parent().unwrap())
                .unwrap()
                .count(),
            1
        );

        let alt = ConfigLocation::from_parts(
            root.path().join("home"),
            work.clone(),
            Some("prefs/actual-name.json".into()),
            None,
        )
        .unwrap();
        assert_eq!(alt.config_path(), Path::new("prefs/actual-name.json"));
        fs::create_dir(work.join("prefs")).unwrap();
        let actual = work.join(alt.config_path());
        let invalid = b"{captured previously interrupted settings";
        let untouched_backup = b"[]";
        fs::write(&actual, invalid).unwrap();
        fs::write(work.join("prefs/actual-name.json.bak"), untouched_backup).unwrap();
        assert_eq!(alt.ensure().unwrap(), defaults);
        assert_eq!(
            fs::read(work.join("prefs/actual-name.json.bak")).unwrap(),
            untouched_backup
        );
        let archive = fs::read_dir(work.join("prefs"))
            .unwrap()
            .map(|p| p.unwrap())
            .find(|p| {
                p.file_name()
                    .to_string_lossy()
                    .starts_with("actual-name.json.invalid-")
            })
            .unwrap();
        assert_eq!(fs::read(archive.path()).unwrap(), invalid);
        assert_eq!(alt.read().unwrap(), defaults);
        assert_eq!(fs::read_dir(work.join("prefs")).unwrap().count(), 3);
    }

    #[test]
    fn never_traverses_a_redirected_config_parent_or_recovers_a_missing_primary() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let outside = root.path().join("unmodified");
        fs::create_dir(&home).unwrap();
        fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, home.join("redirect")).unwrap();
        let escaped = ConfigLocation::from_parts(
            home.clone(),
            root.path().to_path_buf(),
            Some(home.join("redirect/nested/custom.json").into()),
            None,
        )
        .unwrap();
        assert!(escaped.init().is_err());
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);

        let config =
            ConfigLocation::from_parts(home.clone(), root.path().to_path_buf(), None, None)
                .unwrap();
        let default_dir = home.join(".rel-ai-mcp");
        fs::create_dir(&default_dir).unwrap();
        let backup = br#"{"version":7,"workspaces":{"Owned":{"path":"unvisited"}}}"#;
        fs::write(default_dir.join("config.json.bak"), backup).unwrap();
        assert_eq!(config.read().unwrap_err().kind(), io::ErrorKind::NotFound);
        assert!(
            config.ensure().unwrap()["workspaces"]
                .as_object()
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            fs::read(default_dir.join("config.json.bak")).unwrap(),
            backup
        );
    }
}
