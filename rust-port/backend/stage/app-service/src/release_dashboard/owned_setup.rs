//! One owner-private Setup Guide slot. Never mutates or creates legacy state.
use super::{
    browse_bootstrap::PeerLease,
    setup_status::{self, Observation, Workspaces},
};
use relai_rust::normal_config::{OwnedDefaultStorage, SetupStatusDirectory};
use serde::de::{self, Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::{Value, json};
use std::{
    ffi::{CStr, CString, OsStr},
    fs::{File, Metadata, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};
const DIR: &CStr = c"rust-setup-guide";
const SLOT: &CStr = c"progress-v1.json";
const LIMIT: u64 = 1024;
static NEXT: AtomicU64 = AtomicU64::new(0);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Source {
    None,
    Desktop,
    Overview,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Terminal {
    pub(super) completed: bool,
    pub(super) migrated: bool,
    pub(super) source: Source,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Pending,
    Skipped,
    LegacyTerminal { terminal: Terminal },
}
impl Stage {
    fn view(self) -> Value {
        let (completed, skipped, migrated, source, pending) = match self {
            Self::Pending => (false, false, false, "overview-checklist", true),
            Self::Skipped => (false, true, false, "overview-checklist", false),
            Self::LegacyTerminal {
                terminal:
                    Terminal {
                        completed,
                        migrated,
                        source,
                    },
            } => (
                completed,
                !completed,
                migrated,
                match source {
                    Source::None => "",
                    Source::Desktop => "desktop-setup",
                    Source::Overview => "overview-checklist",
                },
                false,
            ),
        };
        json!({"completed":completed,"skipped":skipped,"migrated":migrated,"source":source,"handoffPending":pending,"needsOnboarding":!completed&&!skipped})
    }
    fn terminal(self) -> bool {
        self != Self::Pending
    }
    fn skipped(self) -> bool {
        matches!(
            self,
            Self::Skipped | Self::LegacyTerminal { terminal: Terminal { completed: false, .. } }
        )
    }
}
#[derive(Default)]
struct Shape {
    completed: Option<bool>,
    skipped: Option<bool>,
    handoff_pending: Option<bool>,
    source: Option<String>,
}
impl<'de> Deserialize<'de> for Shape {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Four;
        impl<'de> Visitor<'de> for Four {
            type Value = Shape;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("released Setup Guide body")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut m: M) -> Result<Shape, M::Error> {
                let mut s = Shape::default();
                while let Some(key) = m.next_key::<String>()? {
                    match key.as_str() {
                        "completed" if s.completed.is_none() => s.completed = Some(m.next_value()?),
                        "skipped" if s.skipped.is_none() => s.skipped = Some(m.next_value()?),
                        "handoffPending" if s.handoff_pending.is_none() => {
                            s.handoff_pending = Some(m.next_value()?)
                        }
                        "source" if s.source.is_none() => s.source = Some(m.next_value()?),
                        _ => return Err(de::Error::custom("duplicate or unknown key")),
                    }
                }
                Ok(s)
            }
        }
        d.deserialize_map(Four)
    }
}
#[derive(Clone, Copy)]
pub(super) enum Input {
    Pending,
    Skip,
    Complete,
}
pub(super) const MAX_BODY: usize = 1024;
pub(super) fn input(body: &[u8]) -> Option<Input> {
    let s: Shape = serde_json::from_slice(body).ok()?;
    if s.source.as_deref() != Some("overview-checklist") {
        return None;
    }
    match (s.completed, s.skipped, s.handoff_pending) {
        (Some(false), Some(false), Some(true)) => Some(Input::Pending),
        (None, Some(true), Some(false)) => Some(Input::Skip),
        (Some(true), None, Some(false)) => Some(Input::Complete),
        _ => None,
    }
}

fn encode(stage: Stage) -> io::Result<Vec<u8>> {
    let setup = match stage {
        Stage::Pending => json!({"stage":"pending"}),
        Stage::Skipped => json!({"stage":"skipped"}),
        Stage::LegacyTerminal {
            terminal:
                Terminal {
                    completed,
                    migrated,
                    source,
                },
        } => json!({
            "stage":"legacy-terminal","completed":completed,"migrated":migrated,
            "source":match source{Source::None=>"",Source::Desktop=>"desktop-setup",Source::Overview=>"overview-checklist"}
        }),
    };
    let mut bytes = serde_json::to_vec(&json!({"version":1,"setup":setup}))?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn decode(buf: &[u8]) -> io::Result<Stage> {
    let doc: Value = serde_json::from_slice(buf)?;
    let value = &doc["setup"];
    let stage = match value["stage"].as_str() {
        Some("pending") => Stage::Pending,
        Some("skipped") => Stage::Skipped,
        Some("legacy-terminal") => Stage::LegacyTerminal {
            terminal: Terminal {
                completed: value["completed"].as_bool().ok_or_else(unavailable)?,
                migrated: value["migrated"].as_bool().ok_or_else(unavailable)?,
                source: match value["source"].as_str() {
                    Some("") => Source::None,
                    Some("desktop-setup") => Source::Desktop,
                    Some("overview-checklist") => Source::Overview,
                    _ => return Err(unavailable()),
                },
            },
        },
        _ => return Err(unavailable()),
    };
    // Only this writer produces canonical records. Byte equality rejects
    // ignored or duplicate fields, alternate schemas and misleading flags.
    if encode(stage)? != buf {
        return Err(unavailable());
    }
    Ok(stage)
}

fn unavailable() -> io::Error {
    io::Error::other("Owner setup progress unavailable.")
}
fn open_at(d: &File, n: &CStr, flags: i32, mode: u32) -> io::Result<File> {
    // SAFETY: live descriptor and fixed/validated C names.
    let fd = unsafe { libc::openat(d.as_raw_fd(), n.as_ptr(), flags | libc::O_CLOEXEC, mode) };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}
fn owned(m: &Metadata) -> bool {
    m.uid() == unsafe { libc::geteuid() }
}
fn dir_id(f: &File, private: bool) -> io::Result<(u64, u64)> {
    let m = f.metadata()?;
    if !owned(&m)
        || !m.is_dir()
        || m.nlink() == 0
        || m.mode() & if private { 0o077 } else { 0o022 } != 0
    {
        return Err(unavailable());
    }
    Ok((m.dev(), m.ino()))
}
fn profile(path: &Path) -> io::Result<File> {
    if !path.is_absolute() {
        return Err(unavailable());
    }
    let mut dir = File::open("/")?;
    for c in path.components() {
        match c {
            Component::RootDir => (),
            Component::Normal(n) => {
                dir = open_at(
                    &dir,
                    &CString::new(n.as_bytes())?,
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW,
                    0,
                )?
            }
            _ => return Err(unavailable()),
        }
    }
    dir_id(&dir, true)?;
    dir_id(
        &open_at(
            &dir,
            c"..",
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW,
            0,
        )?,
        false,
    )?;
    Ok(dir)
}
fn key(m: &Metadata) -> io::Result<([u64; 3], [i64; 4])> {
    if !owned(m) || !m.is_file() || m.nlink() != 1 || m.mode() & 0o7777 != 0o600 || m.len() > LIMIT
    {
        return Err(unavailable());
    }
    Ok((
        [m.dev(), m.ino(), m.len()],
        [m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec()],
    ))
}
#[derive(PartialEq, Eq)]
struct ReadSlot {
    stage: Stage,
    key: ([u64; 3], [i64; 4]),
    buf: Vec<u8>,
}
fn read(d: &File) -> io::Result<Option<ReadSlot>> {
    let pin = match open_at(d, SLOT, libc::O_PATH | libc::O_NOFOLLOW, 0) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    let id = key(&pin.metadata()?)?;
    let mut f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOATIME | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(format!("/proc/self/fd/{}", pin.as_raw_fd()))?;
    if key(&f.metadata()?)? != id {
        return Err(unavailable());
    }
    let mut buf = Vec::new();
    (&mut f).take(LIMIT + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 != id.0[2]
        || key(&f.metadata()?)? != id
        || key(&open_at(d, SLOT, libc::O_PATH | libc::O_NOFOLLOW, 0)?.metadata()?)? != id
    {
        return Err(unavailable());
    }
    let stage = decode(&buf)?;
    Ok(Some(ReadSlot {
        stage,
        key: id,
        buf,
    }))
}
struct Draft<'a> {
    dir: &'a File,
    name: CString,
    linked: bool,
}
impl Draft<'_> {
    fn publish(mut self, replace: bool) -> io::Result<()> {
        let d = self.dir.as_raw_fd();
        let code = unsafe {
            libc::renameat2(
                d,
                self.name.as_ptr(),
                d,
                SLOT.as_ptr(),
                if replace { 0 } else { libc::RENAME_NOREPLACE },
            )
        };
        if code != 0 {
            return Err(io::Error::last_os_error());
        }
        self.linked = false;
        Ok(())
    }
}
impl Drop for Draft<'_> {
    fn drop(&mut self) {
        if self.linked {
            unsafe {
                libc::unlinkat(self.dir.as_raw_fd(), self.name.as_ptr(), 0);
            }
        }
    }
}
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Saved,
    Refused,
    Busy,
    NotOwned,
    Unknown,
}
pub(super) struct Store {
    named: PathBuf,
    profile: File,
    store: File,
    store_id: (u64, u64),
    profile_id: (u64, u64),
    legacy_dir: SetupStatusDirectory,
    legacy_config: OwnedDefaultStorage,
    lease: PeerLease,
}
impl Store {
    pub(super) fn admit(
        named: PathBuf,
        expected: &OsStr,
        legacy_dir: SetupStatusDirectory,
        legacy_config: OwnedDefaultStorage,
        lease: PeerLease,
    ) -> io::Result<Self> {
        let profile = profile(&named)?;
        let profile_id = dir_id(&profile, true)?;
        if !lease.live() || expected != format!("{:x}:{:x}", profile_id.0, profile_id.1).as_str() {
            return Err(unavailable());
        }
        // The parent already holds flock on the profile directory as a
        // lifetime lease. Setup transactions use a fixed, different inode.
        let store = open_at(
            &profile,
            DIR,
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW,
            0,
        )
        .or_else(|e| {
            if e.kind() != io::ErrorKind::NotFound {
                return Err(e);
            }
            if unsafe { libc::mkdirat(profile.as_raw_fd(), DIR.as_ptr(), 0o700) } != 0 {
                let errno = io::Error::last_os_error();
                if errno.kind() != io::ErrorKind::AlreadyExists {
                    return Err(errno);
                }
            }
            profile.sync_all()?;
            open_at(
                &profile,
                DIR,
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW,
                0,
            )
        })?;
        let store_id = dir_id(&store, true)?;
        if profile_id.0 != store_id.0 || profile_id == store_id {
            return Err(unavailable());
        }
        let this = Self {
            named,
            profile,
            store,
            store_id,
            profile_id,
            legacy_dir,
            legacy_config,
            lease,
        };
        // An unavailable or corrupt owned record must not fall back to a
        // possibly newer legacy pending bit. Keep this scoped store withheld.
        let _ = this.seed_terminal();
        Ok(this)
    }
    fn pinned(&self) -> io::Result<()> {
        if dir_id(&self.profile, true)? != self.profile_id
            || dir_id(&profile(&self.named)?, true)? != self.profile_id
            || dir_id(&self.store, true)? != self.store_id
            || dir_id(
                &open_at(
                    &self.profile,
                    DIR,
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW,
                    0,
                )?,
                true,
            )? != self.store_id
        {
            return Err(unavailable());
        }
        Ok(())
    }
    pub(super) fn owns_session(&self, now: Instant, cookie: Option<([u8; 32], Instant)>) -> bool {
        self.lease.owns_setup_session(now, cookie)
    }
    fn legacy(&self) -> io::Result<([u8; 32], Observation)> {
        let cfg = self.legacy_config.observe()?;
        if (cfg.state_dev, cfg.state_ino) == self.profile_id
            || (cfg.state_dev, cfg.state_ino) == self.store_id
        {
            return Err(unavailable());
        }
        let projects = if cfg.workspace_count == 0 {
            Workspaces::None
        } else {
            Workspaces::Present
        };
        let obs = self
            .legacy_dir
            .read_current(|d| {
                let m = d.metadata().ok()?;
                ((m.dev(), m.ino()) == (cfg.state_dev, cfg.state_ino))
                    .then(|| setup_status::observe_for_owner(d, projects))
            })
            .ok_or_else(unavailable)?;
        let after = self.legacy_config.observe()?;
        if cfg.config_revision != after.config_revision
            || cfg.workspace_count != after.workspace_count
        {
            return Err(unavailable());
        }
        if matches!(obs, Observation::Unsafe | Observation::Invalid) {
            return Err(unavailable());
        }
        Ok((cfg.config_revision, obs))
    }
    fn terminal(obs: Observation, initialized: bool) -> Option<Stage> {
        let status = match obs {
            Observation::Primary(s) | Observation::Recovered(s) => Some(s),
            Observation::Absent(s) if !initialized => s,
            _ => None,
        }?;
        status
            .terminal()
            .map(|terminal| Stage::LegacyTerminal { terminal })
    }
    fn lock(&self) -> io::Result<Option<File>> {
        // Independent flock description. No lockfile in the legacy directory.
        let d = open_at(
            &self.store,
            c".",
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW,
            0,
        )?;
        match d.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
            Err(std::fs::TryLockError::Error(error)) => return Err(error),
        }
        self.pinned()?;
        Ok(Some(d))
    }
    fn commit(
        &self,
        d: &File,
        prev: &Option<ReadSlot>,
        legacy: ([u8; 32], Observation),
        stage: Stage,
    ) -> io::Result<()> {
        let name = CString::new(format!(
            ".rust-setup-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ))?;
        let mut file = open_at(
            d,
            &name,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW,
            0o600,
        )?;
        let draft = Draft {
            dir: d,
            name,
            linked: true,
        };
        let bytes = encode(stage)?;
        key(&file.metadata()?)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        self.pinned()?;
        if !self.lease.live() || &read(d)? != prev || self.legacy()? != legacy {
            return Err(unavailable());
        }
        draft.publish(prev.is_some())?;
        d.sync_all()?;
        self.pinned()?;
        if !self.lease.live() || self.legacy()? != legacy || read(d)?.is_none_or(|r| r.buf != bytes)
        {
            return Err(unavailable());
        }
        Ok(())
    }
    fn seed_terminal(&self) -> io::Result<()> {
        let d = self.lock()?.ok_or_else(unavailable)?;
        let old = read(&d)?;
        if old.as_ref().is_some_and(|r| r.stage.terminal()) {
            return Ok(());
        }
        let legacy = self.legacy()?;
        if let Some(terminal) = Self::terminal(legacy.1, old.is_some()) {
            self.commit(&d, &old, legacy, terminal)?;
        }
        Ok(())
    }
    pub(super) fn view(&self) -> Option<Value> {
        self.pinned().ok()?;
        let old = read(&self.store).ok()?;
        let stored = old.as_ref().map(|r| r.stage);
        // A local skip or sanitized terminal remains terminal even if an
        // old CLI replaces/removes the whole legacy state after launch.
        let result = if let Some(stage) = stored.filter(|s| s.terminal()) {
            stage.view()
        } else {
            let (_, legacy) = self.legacy().ok()?;
            if let Some(terminal) = Self::terminal(legacy, old.is_some()) {
                terminal.view()
            } else if let Some(stage) = stored {
                stage.view()
            } else {
                legacy.display_status()?.aggregate()
            }
        };
        self.pinned().ok()?;
        (read(&self.store).ok()? == old).then_some(result)
    }
    pub(super) fn apply(
        &self,
        input: Input,
        deadline: Instant,
        cookie: impl Fn() -> Option<([u8; 32], Instant)>,
    ) -> Outcome {
        let current = || {
            let session = cookie();
            (Instant::now(), session)
        };
        let admit = || {
            let (now, session) = current();
            if !self.owns_session(now, session) {
                Err(Outcome::NotOwned)
            } else if now >= deadline {
                Err(Outcome::Unknown)
            } else {
                Ok(())
            }
        };
        if let Err(reason) = admit() {
            return reason;
        }
        if matches!(input, Input::Complete) {
            return Outcome::Refused;
        }
        let attempt = (|| {
            let Some(d) = self.lock()? else {
                return Ok(Outcome::Busy);
            };
            // Recheck exact session and deadline after taking the pinned
            // store lock. Busy is the only retryable outcome and has not
            // inspected the record or attempted a write.
            if let Err(reason) = admit() {
                return Ok(reason);
            }
            let old = read(&d)?;
            let seen = old.as_ref().map(|r| r.stage);
            let wanted = match input {
                Input::Pending => Stage::Pending,
                Input::Skip => Stage::Skipped,
                Input::Complete => return Ok(Outcome::Refused),
            };
            let legacy = self.legacy()?;
            if let Some(terminal) = Self::terminal(legacy.1, old.is_some()) {
                // Once independently observed in an owned transaction, seal
                // terminal in our scope before any later pending could race it.
                if !seen.is_some_and(Stage::terminal) {
                    self.commit(&d, &old, legacy, terminal)?;
                    return Ok(Outcome::Refused);
                }
                // An existing verified skip can be acknowledged without
                // replacing either record. A completed or conflicting state
                // must not accept an explicit Skip or reopen as pending.
                if wanted != Stage::Skipped || !seen.is_some_and(Stage::skipped) || !terminal.skipped() {
                    return Ok(Outcome::Refused);
                }
            }
            if seen == Some(wanted) || (wanted == Stage::Skipped && seen.is_some_and(Stage::skipped)) {
                // No rewrite. Confirm the exact current record and disk
                // scope again before acknowledgement.
                let slot = open_at(
                    &d,
                    SLOT,
                    libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK,
                    0,
                )?;
                slot.sync_all()?;
                d.sync_all()?;
                self.pinned()?;
                let (now, session) = current();
                if !self.owns_session(now, session)
                    || self.legacy()? != legacy
                    || read(&d)? != old
                {
                    return Err(unavailable());
                }
                return Ok(Outcome::Saved);
            }
            if seen.is_some_and(Stage::terminal) {
                return Ok(Outcome::Refused);
            }
            self.commit(&d, &old, legacy, wanted)?;
            let (now, session) = current();
            if !self.owns_session(now, session) {
                return Err(unavailable());
            }
            Ok::<_, io::Error>(Outcome::Saved)
        })();
        attempt.unwrap_or(Outcome::Unknown)
    }
}
