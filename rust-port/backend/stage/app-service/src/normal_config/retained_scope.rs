//! Read-only startup seal for one owner-supplied repository alias and literal
//! leaf. Not a workspace resolver or a general collection-policy parser.
use super::{ConfigLocation, Directory, c_name, owner};
use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    ffi::{CStr, CString},
    fmt,
    fs::{File, Metadata, OpenOptions},
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{FileExt, MetadataExt, OpenOptionsExt},
        },
    },
    path::{Path, PathBuf},
};

const LIMIT: u64 = 64 * 1024;

// A Value alone silently collapses duplicate object keys. Refuse ambiguous
// input at every level, including escaped spellings, before normalizing.
struct Unique;
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Walk;
        impl<'de> Visitor<'de> for Walk {
            type Value = Unique;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("unique JSON object keys")
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Unique, E> {
                Ok(Unique)
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Unique, E> {
                Ok(Unique)
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Unique, E> {
                Ok(Unique)
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Unique, E> {
                Ok(Unique)
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Unique, E> {
                Ok(Unique)
            }
            fn visit_unit<E: de::Error>(self) -> Result<Unique, E> {
                Ok(Unique)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Unique, A::Error> {
                while a.next_element::<Unique>()?.is_some() {}
                Ok(Unique)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Unique, A::Error> {
                let mut keys = BTreeSet::new();
                while let Some(k) = a.next_key::<String>()? {
                    if !keys.insert(k) {
                        return Err(de::Error::custom("duplicate key"));
                    }
                    a.next_value::<Unique>()?;
                }
                Ok(Unique)
            }
        }
        d.deserialize_any(Walk)
    }
}

#[derive(PartialEq, Eq)]
struct Id(u64, u64, u32, u32, u32);
fn id(m: &Metadata) -> Id {
    Id(m.dev(), m.ino(), m.mode(), m.uid(), m.gid())
}
fn stable(a: &Metadata, b: &Metadata) -> bool {
    id(a) == id(b) && a.nlink() == b.nlink() && super::stamp(a) == super::stamp(b)
}
fn private_dir(m: &Metadata) -> bool {
    m.is_dir() && m.uid() == owner() && m.mode() & 0o7777 == 0o700
}
/// First Markdown profile is the exact case-sensitive root README selected by
/// the same closed task, principal, current policy and recorded commit seal.
/// Not a directory or Markdown extension grant.
pub(crate) fn retained_markdown_leaf(s: &str) -> bool {
    s == "README.md"
}

fn ordinary_leaf(s: &str) -> bool {
    if retained_markdown_leaf(s) {
        return crate::released_read::ordinary(s);
    }
    let Some(stem) = s.strip_suffix(".txt") else {
        return false;
    };
    (1..=61).contains(&stem.len())
        && stem.as_bytes()[0].is_ascii_alphanumeric()
        && stem
            .bytes()
            .all(|x| x.is_ascii_alphanumeric() || matches!(x, b'-' | b'_'))
        && crate::released_read::ordinary(s)
}
fn alias_ok(s: &str) -> bool {
    (1..=80).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        && !matches!(
            s,
            "constructor"
                | "hasOwnProperty"
                | "isPrototypeOf"
                | "propertyIsEnumerable"
                | "toString"
                | "valueOf"
                | "toLocaleString"
        )
}
fn literal_root(p: &Path) -> bool {
    let b = p.as_os_str().as_bytes();
    p.is_absolute()
        && (2..=4095).contains(&b.len())
        && !b
            .iter()
            .any(|c| c.is_ascii_control() || *c == b'\\' || *c == b':')
        && ![
            b"etc".as_slice(),
            b"usr",
            b"bin",
            b"sbin",
            b"var",
            b"dev",
            b"proc",
            b"sys",
            b"root",
            b"boot",
            b"run",
            b"opt",
            b"snap",
            b"lib",
            b"lib64",
            b"System",
            b"Library",
            b"Applications",
            b"Windows",
            b"Program Files",
            b"Program Files (x86)",
        ]
        .iter()
        .any(|v| {
            b[1..]
                .split(|c| *c == b'/')
                .next()
                .is_some_and(|top| top.eq_ignore_ascii_case(v))
        })
        && !b[1..].split(|c| *c == b'/').any(|v| {
            v.is_empty()
                || v.starts_with(b".")
                || [
                    b"secret".as_slice(),
                    b"secrets",
                    b"credential",
                    b"credentials",
                ]
                .iter()
                .any(|c| v.eq_ignore_ascii_case(c))
        })
        && p.to_str()
            .and_then(|s| crate::workspace_root(s, "Workspace").ok())
            .is_some_and(|checked| checked.as_os_str() == p.as_os_str())
}
// Strict subshape test: no arbitrary nested overrides are silently dropped.
// Known numeric tuning fields can serialize as 1 instead of 1.0.
fn subshape(v: &Value, normalized: &Value) -> bool {
    match v {
        Value::Object(o) => normalized.as_object().is_some_and(|n| {
            o.iter()
                .all(|(k, v)| n.get(k).is_some_and(|a| subshape(v, a)))
        }),
        Value::Number(_) => normalized.is_number() && v.as_f64() == normalized.as_f64(),
        _ => v == normalized,
    }
}
fn policy(
    loc: &ConfigLocation,
    raw: &Value,
    admitted: &Value,
    alias: &str,
    root: &Path,
) -> Option<()> {
    let root_s = root.to_str()?;
    let n = loc.normalize(raw).ok()?;
    if &n != admitted
        || raw.get("version")?.as_u64() != Some(7)
        || raw.get("workspaces")?.as_object()?.len() != 1
    {
        return None;
    }
    let w = raw.get("workspaces")?.get(alias)?.as_object()?;
    if w.get("path")?.as_str()? != root_s {
        return None;
    }
    let defaults = loc
        .normalize(&json!({"workspaces":{(alias):{"path":root_s}}}))
        .ok()?;
    let nw = &n["workspaces"][alias];
    if nw != &defaults["workspaces"][alias] || n["projectAccess"] != defaults["projectAccess"] {
        return None;
    }
    for (k, v) in w {
        let known = match k.as_str() {
            "path" => true,
            "sourcePaths" => v == &json!([]) || v == &json!([root_s]),
            "context" => subshape(v, &nw["context"]),
            "repoSlug" | "validationRules" => v == &nw[k],
            // Stock release strips these legacy fields: accept empty maps only.
            "commands" | "testCommands" => v.as_object().is_some_and(|o| o.is_empty()),
            _ => false,
        };
        if !known {
            return None;
        }
    }
    for (k, v) in raw.as_object()? {
        let ok = match k.as_str() {
            "workspaces" => true,
            "auditLogPath" => v.as_str() == Some("") || v == &n[k],
            "telemetry" => v.as_object().is_some_and(|o| {
                o.iter().all(|(k, v)| {
                    if k == "usageReportingEnabled" {
                        v == &Value::Bool(false)
                    } else {
                        n["telemetry"].get(k).is_some_and(|val| subshape(v, val))
                    }
                })
            }),
            _ => n.get(k).is_some_and(|val| subshape(v, val)),
        };
        if !ok {
            return None;
        }
    }
    // Do not authorize operating-system roots, the user's home, the config
    // directory itself or any containing/enclosed known state location.
    let state = loc.state_dir(&n);
    let configured = Path::new(n["stateDir"].as_str()?);
    let audit = Path::new(n["auditLogPath"].as_str()?);
    if loc.home().starts_with(root)
        || audit.starts_with(root)
        || [loc.absolute_path().parent()?, configured, &state]
            .iter()
            .any(|p| {
                !p.is_absolute()
                    || p.as_os_str() != crate::lexical_absolute(p).as_os_str()
                    || p.starts_with(root)
                    || root.starts_with(p)
            })
    {
        return None;
    }
    Some(())
}

#[repr(C)]
struct OpenHow {
    flags: u64,
    mode: u64,
    resolve: u64,
}
fn pin_child(dir: &File, name: &CStr) -> io::Result<File> {
    // NO_XDEV | NO_SYMLINKS | BENEATH. O_PATH never opens a device or FIFO
    // for I/O; with O_NOFOLLOW the final symlink itself may be returned.
    let how = OpenHow {
        flags: (libc::O_PATH | libc::O_CLOEXEC | libc::O_NOFOLLOW) as u64,
        mode: 0,
        resolve: 1 | 4 | 8,
    };
    // SAFETY: borrowed dir and name remain alive, Linux open_how has three u64s.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            dir.as_raw_fd(),
            name.as_ptr(),
            &how,
            size_of::<OpenHow>(),
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful openat2 returns a fresh owned descriptor.
    Ok(unsafe { File::from_raw_fd(fd as _) })
}
fn no_ignore(dir: &File) -> bool {
    matches!(pin_child(dir,c".relaiignore"),Err(e) if e.raw_os_error()==Some(libc::ENOENT))
}

struct ConfigSlot {
    path: PathBuf,
    name: CString,
    dir: Directory,
    dir_meta: Metadata,
    file: File,
    meta: Metadata,
    bytes: Vec<u8>,
}
impl ConfigSlot {
    fn capture(loc: &ConfigLocation) -> Option<Self> {
        let dir = loc.directory(false).ok()?;
        let path = loc.absolute_path().parent()?.to_owned();
        let dir_meta = dir.0.metadata().ok()?;
        if !private_dir(&dir_meta) {
            return None;
        }
        let name = loc.name().ok()?;
        let pin = pin_child(&dir.0, &name).ok()?;
        let meta = pin.metadata().ok()?;
        if !meta.is_file()
            || meta.uid() != owner()
            || meta.nlink() != 1
            || !matches!(meta.mode() & 0o7777, 0o400 | 0o600)
            || meta.len() == 0
            || meta.len() > LIMIT
        {
            return None;
        }
        // Read only through the verified regular-file descriptor. Never open
        // backup/recovery slots, take a lock, repair a mode, create or publish.
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_CLOEXEC | libc::O_NONBLOCK | libc::O_NOATIME)
            .open(format!("/proc/self/fd/{}", pin.as_raw_fd()))
            .ok()?;
        if !stable(&meta, &file.metadata().ok()?) {
            return None;
        }
        let mut bytes = vec![0u8; meta.len() as usize];
        file.read_exact_at(&mut bytes, 0).ok()?;
        let out = Self {
            path,
            name,
            dir,
            dir_meta,
            file,
            meta,
            bytes,
        };
        out.current().then_some(out)
    }
    fn identity(&self) -> Option<()> {
        if id(&Directory::open(&self.path, false).ok()?.0.metadata().ok()?) != id(&self.dir_meta)
            || id(&self.dir.0.metadata().ok()?) != id(&self.dir_meta)
            || !stable(
                &pin_child(&self.dir.0, &self.name).ok()?.metadata().ok()?,
                &self.meta,
            )
            || !stable(&self.file.metadata().ok()?, &self.meta)
        {
            return None;
        }
        Some(())
    }
    fn current(&self) -> bool {
        if self.identity().is_none() {
            return false;
        }
        let mut now = vec![0u8; self.bytes.len()];
        self.file.read_exact_at(&mut now, 0).is_ok()
            && now == self.bytes
            && self.identity().is_some()
    }
}

/// Construct only from the owner-side startup selection; a dashboard request
/// can compare against this selection but cannot create or extend it.
pub struct RetainedDiffScope {
    alias: String,
    root: PathBuf,
    leaf: String,
    slot: ConfigSlot,
    repo: Directory,
    rm: Metadata,
    entry: File,
    em: Metadata,
    name: CString,
}

impl ConfigLocation {
    pub fn retained_diff_scope(
        &self,
        admitted_normalized: &Value,
        trusted_alias: &str,
        trusted_root: &Path,
        trusted_leaf: &str,
    ) -> Option<RetainedDiffScope> {
        if !alias_ok(trusted_alias) || !ordinary_leaf(trusted_leaf) || !literal_root(trusted_root) {
            return None;
        }
        let slot = ConfigSlot::capture(self)?;
        serde_json::from_slice::<Unique>(&slot.bytes).ok()?;
        let raw = serde_json::from_slice(&slot.bytes).ok()?;
        policy(self, &raw, admitted_normalized, trusted_alias, trusted_root)?;
        let repo = Directory::open(trusted_root, false).ok()?;
        let rm = repo.0.metadata().ok()?;
        if !rm.is_dir() || rm.mode() & 0o7000 != 0 || !no_ignore(&repo.0) {
            return None;
        }
        let name = c_name(trusted_leaf.as_ref()).ok()?;
        let entry = pin_child(&repo.0, &name).ok()?;
        let em = entry.metadata().ok()?;
        if !em.is_file()
            || em.nlink() != 1
            || em.uid() != owner()
            || em.mode() & 0o7133 != 0
            || em.mode() & 0o400 == 0
            || em.dev() != rm.dev()
        {
            return None;
        }
        let result = RetainedDiffScope {
            alias: trusted_alias.into(),
            root: trusted_root.into(),
            leaf: trusted_leaf.into(),
            slot,
            repo,
            rm,
            entry,
            em,
            name,
        };
        result.still_current().then_some(result)
    }
}
impl RetainedDiffScope {
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn leaf(&self) -> &str {
        &self.leaf
    }
    pub fn alias(&self) -> &str {
        &self.alias
    }
    fn policy_current(&self) -> Option<()> {
        let named = Directory::open(&self.root, false).ok()?;
        if !stable(&self.rm, &named.0.metadata().ok()?)
            || !stable(&self.rm, &self.repo.0.metadata().ok()?)
            || !no_ignore(&self.repo.0)
            || !stable(&self.em, &self.entry.metadata().ok()?)
            || !stable(
                &self.em,
                &pin_child(&self.repo.0, &self.name).ok()?.metadata().ok()?,
            )
        {
            return None;
        }
        Some(())
    }
    pub fn still_current(&self) -> bool {
        self.policy_current().is_some() && self.slot.current() && self.policy_current().is_some()
    }
    /// The callback is trusted in-process integration code, never supplied by
    /// a request. It must not use or retain the descriptor for unrelated I/O.
    pub fn read_current<T>(
        &self,
        expected_alias: &str,
        expected_root: &Path,
        expected_leaf: &str,
        read: impl FnOnce(&File) -> Option<T>,
    ) -> Option<T> {
        if self.alias != expected_alias
            || self.root.as_os_str() != expected_root.as_os_str()
            || self.leaf != expected_leaf
            || !self.still_current()
        {
            return None;
        }
        let observed = read(&self.repo.0)?;
        self.still_current().then_some(observed)
    }
}
