//! Detached Linux read-only setup status. The caller owns the directory fd and
//! supplies only facts from an already admitted config. No write/recovery path.
use serde::de::{self, Deserialize, Deserializer, IgnoredAny, MapAccess, Visitor};
use serde_json::{Value, json};
use std::{
    ffi::CStr,
    fmt,
    fs::{File, Metadata, OpenOptions},
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
};

const LIMIT: usize = 1024 * 1024;
const MAIN: &CStr = c"onboarding.json";
const BACKUP: &CStr = c"onboarding.json.bak";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Workspaces {
    None,
    Present,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Empty,
    Desktop,
    Overview,
    Redacted,
}

impl Source {
    fn wire(self) -> &'static str {
        match self {
            Self::Empty | Self::Redacted => "",
            Self::Desktop => "desktop-setup",
            Self::Overview => "overview-checklist",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    completed: bool,
    skipped: bool,
    migrated: bool,
    pending: bool,
    source: Source,
}

impl Status {
    const EMPTY: Self = Self {
        completed: false,
        skipped: false,
        migrated: false,
        pending: false,
        source: Source::Empty,
    };
    pub(super) fn terminal(self) -> Option<super::owned_setup::Terminal> {
        if (self.completed || self.skipped) && !self.pending {
            Some(super::owned_setup::Terminal {
                completed: self.completed,
                migrated: self.migrated,
                source: match self.source {
                    Source::Overview => super::owned_setup::Source::Overview,
                    Source::Desktop => super::owned_setup::Source::Desktop,
                    Source::Empty | Source::Redacted => super::owned_setup::Source::None,
                },
            })
        } else { None }
    }
    pub fn aggregate(self) -> Value {
        json!({
            "completed":self.completed, "skipped":self.skipped, "migrated":self.migrated,
            "source":self.source.wire(), "handoffPending":self.pending,
            "needsOnboarding":!self.completed && !self.skipped,
        })
    }
}

/// Disk provenance, not Dashboard API or a persisted state field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Observation {
    Primary(Status),
    Recovered(Status),
    Absent(Option<Status>),
    Invalid,
    Unsafe,
}

impl Observation {
    /// Unavailable is None. Never turn uncertain evidence into synthetic false
    /// flags or a true pending signal; callers must omit the whole wire field.
    pub fn display_status(self) -> Option<Status> {
        match self {
            Self::Primary(s) | Self::Recovered(s) => Some(s),
            Self::Absent(s) => s,
            Self::Invalid | Self::Unsafe => None,
        }
    }
}

#[derive(Default)]
struct SetupFields {
    completed: Option<bool>,
    skipped: Option<bool>,
    migrated: Option<bool>,
    pending: Option<bool>,
    source: Option<Source>,
    unsupported: bool,
}

impl SetupFields {
    fn validated(self) -> Option<Status> {
        let s = Status {
            completed: self.completed.unwrap_or(false),
            skipped: self.skipped.unwrap_or(false),
            migrated: self.migrated.unwrap_or(false),
            pending: self.pending.unwrap_or(false),
            source: self.source.unwrap_or(Source::Empty),
        };
        if self.unsupported
            || (s.completed && s.skipped)
            || ((s.completed || s.skipped) && s.pending)
            // An object with no meaningful signal cannot establish first run.
            || (!s.completed && !s.skipped && !s.pending
                && (self.completed.is_none() || self.skipped.is_none()))
        {
            None
        } else {
            Some(s)
        }
    }
}

impl<'de> Deserialize<'de> for SetupFields {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Fields;
        impl<'de> Visitor<'de> for Fields {
            type Value = SetupFields;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an onboarding record")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<SetupFields, M::Error> {
                let mut s = SetupFields::default();
                let mut seen = 0u8;
                while let Some(k) = map.next_key::<String>()? {
                    let (bit, flag) = match k.as_str() {
                        "completed" => (1, Some(&mut s.completed)),
                        "skipped" => (2, Some(&mut s.skipped)),
                        "migrated" => (4, Some(&mut s.migrated)),
                        "handoffPending" => (8, Some(&mut s.pending)),
                        "source" => (16, None),
                        _ => {
                            map.next_value::<IgnoredAny>()?;
                            continue;
                        }
                    };
                    if seen & bit != 0 {
                        s.unsupported = true;
                        map.next_value::<IgnoredAny>()?;
                        continue;
                    }
                    seen |= bit;
                    if let Some(flag) = flag {
                        let raw = map.next_value::<Value>()?;
                        *flag = raw.as_bool();
                        s.unsupported |= flag.is_none();
                    } else {
                        let raw = map.next_value::<Value>()?;
                        s.source = match raw.as_str() {
                            Some("") => Some(Source::Empty),
                            Some("desktop-setup") => Some(Source::Desktop),
                            Some("overview-checklist") => Some(Source::Overview),
                            Some(_) => Some(Source::Redacted),
                            None => None,
                        };
                        s.unsupported |= s.source.is_none();
                    }
                }
                Ok(s)
            }
            // Reject non-object JSON as corrupt, matching the released
            // validator's backup eligibility. Never deserialize sequences.
            fn visit_seq<A: de::SeqAccess<'de>>(self, _seq: A) -> Result<Self::Value, A::Error> {
                Err(de::Error::invalid_type(de::Unexpected::Seq, &self))
            }
        }
        d.deserialize_map(Fields)
    }
}

#[derive(Debug)]
enum Slot {
    Absent,
    Present(Status, Metadata),
    Corrupt(Metadata),
    Unsupported,
    Unsafe,
}

fn same(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev()
        && a.ino() == b.ino()
        && a.mode() == b.mode()
        && a.len() == b.len()
        && a.uid() == b.uid()
        && a.nlink() == b.nlink()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
}

fn owner() -> u32 {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() }
}
fn private_dir(m: &Metadata) -> bool {
    m.is_dir() && m.uid() == owner() && m.mode() & 0o077 == 0
}
fn private_file(m: &Metadata) -> bool {
    m.is_file() && m.uid() == owner() && m.mode() & 0o077 == 0 && m.nlink() == 1
}

fn path_at(dir: &File, name: &CStr) -> io::Result<File> {
    // SAFETY: fixed C string and a live fd. O_PATH obtains a descriptor
    // without opening the underlying object for I/O, including devices.
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd == -1 {
        Err(io::Error::last_os_error())
    } else {
        // SAFETY: openat returned a new descriptor which File will own.
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

fn unchanged(dir: &File, name: &CStr, last: &Metadata) -> bool {
    path_at(dir, name)
        .and_then(|f| f.metadata())
        .is_ok_and(|m| private_file(&m) && same(last, &m))
}

fn slot(dir: &File, name: &CStr) -> Slot {
    let pin = match path_at(dir, name) {
        Ok(p) => p,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Slot::Absent,
        Err(_) => return Slot::Unsafe,
    };
    let Ok(before) = pin.metadata() else {
        return Slot::Unsafe;
    };
    if !private_file(&before) || before.len() > LIMIT as u64 {
        return Slot::Unsafe;
    }
    // Reopen the pinned *regular* file through the Linux fd link, not the
    // mutable directory name. NOATIME avoids profile metadata changes.
    // An unavailable procfs, fd mismatch, or unsupported flag fails closed.
    let Ok(mut file) = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOATIME | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(format!("/proc/self/fd/{}", pin.as_raw_fd()))
    else {
        return Slot::Unsafe;
    };
    if !file.metadata().is_ok_and(|m| same(&before, &m)) {
        return Slot::Unsafe;
    }
    let mut bytes = Vec::new();
    if (&mut file)
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 != before.len()
        || !file.metadata().is_ok_and(|after| same(&before, &after))
        || !unchanged(dir, name, &before)
    {
        return Slot::Unsafe;
    }
    match serde_json::from_slice::<SetupFields>(&bytes) {
        Ok(fields) => fields
            .validated()
            .map_or(Slot::Unsupported, |s| Slot::Present(s, before)),
        // Syntax/EOF and root shape are the same corruption signals as release.
        Err(_) => Slot::Corrupt(before),
    }
}

/// Never creates a lockfile, config, recovery or onboarding record. State may
/// change after return. This is display, never a write precondition or authority.
pub fn observe(dir: &File, workspaces: Workspaces) -> Observation {
    let Ok(before) = dir.metadata() else {
        return Observation::Unsafe;
    };
    if !private_dir(&before) {
        return Observation::Unsafe;
    }
    let observation = match slot(dir, MAIN) {
        Slot::Absent => Observation::Absent(match workspaces {
            Workspaces::None => Some(Status::EMPTY),
            Workspaces::Present => Some(Status {
                completed: true,
                migrated: true,
                ..Status::EMPTY
            }),
            Workspaces::Unknown => None,
        }),
        Slot::Present(s, _) => Observation::Primary(s),
        Slot::Corrupt(primary) => match slot(dir, BACKUP) {
            Slot::Present(s, backup)
                if unchanged(dir, MAIN, &primary) && unchanged(dir, BACKUP, &backup) =>
            {
                Observation::Recovered(s)
            }
            Slot::Unsafe | Slot::Present(..) => Observation::Unsafe,
            _ => Observation::Invalid,
        },
        Slot::Unsupported => Observation::Invalid,
        Slot::Unsafe => Observation::Unsafe,
    };
    if dir.metadata().is_ok_and(|after| same(&before, &after)) {
        observation
    } else {
        Observation::Unsafe
    }
}


/// The writable owner never treats orphan evidence as a first run. Passive
/// release-compatible reading elsewhere keeps its existing semantics.
pub(super) fn observe_for_owner(dir:&File,workspaces:Workspaces)->Observation {
    let Ok(before)=dir.metadata() else{return Observation::Unsafe};
    let seen=observe(dir,workspaces);
    if matches!(seen,Observation::Absent(..))
        && !matches!(path_at(dir,BACKUP),Err(e) if e.kind()==io::ErrorKind::NotFound)
    {return Observation::Unsafe}
    if dir.metadata().is_ok_and(|after|same(&before,&after)){seen}else{Observation::Unsafe}
}
