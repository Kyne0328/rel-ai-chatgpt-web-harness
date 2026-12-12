//! Bounded, sequential skill observations across one-shot installed requests.
//! The host holds only the opaque cursor for the current authenticated scope.
//! No path or authority comes from that cursor. Source identity and the
//! observed candidate metadata are rechecked before publishing an inventory.
use super::*;
use icu_collator::{Collator, CollatorBorrowed, options::CollatorOptions};
use icu_locale_core::locale;
use relai_config_domain::{epoch_millis, iso_from_epoch_millis};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{cell::Cell, os::unix::fs::MetadataExt, time::Instant};

const UNITS: usize = 2048;
const BYTES: usize = 16 * 1024 * 1024;
const PAGE: Duration = Duration::from_millis(250);
const LIFETIME: u64 = 60_000;
const SOURCES: [&str; 3] = ["project", "extension", "user"];
const CHANGED: &str = "source-changed";
const UNREADABLE: &str = "source-unreadable";
const MAX_PROGRESS: usize = 512 * 1024;
type Hash = [u8; 32];

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    source: usize,
    folder: String,
    name: String,
    description: Value,
}
impl Entry {
    fn public(&self) -> Value {
        let path = match self.source {
            0 => format!(".agents/skills/{}/SKILL.md", self.folder),
            1 => format!("extension:{}", self.folder),
            _ => format!("user:{}", self.name),
        };
        json!({"source":SOURCES[self.source],"name":self.name,"description":self.description,"path":path})
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Scan {
    scope: Hash,
    roots: Hash,
    id: String,
    started: u64,
    expires: u64,
    total_units: u64,
    total_bytes: u64,
    source: usize,
    verifying: bool,
    last: usize,
    offset: i64,
    observed: Hash,
    expected: [Hash; 3],
    records: Vec<Entry>,
}

struct Budget {
    start: Instant,
    units: usize,
    bytes: usize,
}
impl Budget {
    fn available(&self) -> bool {
        self.units < UNITS && self.bytes < BYTES && self.start.elapsed() < PAGE
    }
    fn charge(&mut self, units: usize, bytes: usize) -> bool {
        if units > UNITS - self.units || bytes > BYTES - self.bytes {
            return false;
        }
        self.units += units;
        self.bytes += bytes;
        true
    }
}

fn metadata(meta: &Metadata) -> [u64; 9] {
    [
        meta.dev(),
        meta.ino(),
        meta.mode() as u64,
        meta.len(),
        meta.nlink(),
        meta.mtime() as u64,
        meta.mtime_nsec() as u64,
        meta.ctime() as u64,
        meta.ctime_nsec() as u64,
    ]
}

fn roots_stamp(roots: &[Option<PathBuf>; 3]) -> Hash {
    let mut state = Sha256::new();
    for path in roots {
        state.update([u8::from(path.is_some())]);
        if let Some(path) = path {
            state.update(path.as_os_str().as_encoded_bytes());
            state.update([0]);
            if let Ok(value) = fs::symlink_metadata(path) {
                for item in metadata(&value) {
                    state.update(item.to_le_bytes());
                }
            }
        }
    }
    state.finalize().into()
}

fn update(digest: &mut Hash, name: &str, stamp: &[u8]) {
    let mut hash = Sha256::new();
    hash.update(*digest);
    hash.update(name.as_bytes());
    hash.update([0]);
    hash.update(stamp);
    *digest = hash.finalize().into();
}

impl Scan {
    // Keep the earliest 100 unique names in source/folder order irrespective
    // of physical readdir order. Duplicate lower-priority aliases never win.
    fn offer(&mut self, row: Entry, collator: &CollatorBorrowed<'_>) {
        let compare = |a: &Entry, b: &Entry| {
            a.source
                .cmp(&b.source)
                .then_with(|| collator.compare(&a.folder, &b.folder))
                .then_with(|| a.folder.cmp(&b.folder))
        };
        if let Some(index) = self.records.iter().position(|entry| entry.name == row.name) {
            if !compare(&row, &self.records[index]).is_lt() {
                return;
            }
            self.records.remove(index);
        }
        let index = self
            .records
            .partition_point(|entry| compare(entry, &row).is_lt());
        if index < MAX_SKILLS {
            self.records.insert(index, row);
            self.records.truncate(MAX_SKILLS);
        }
    }

    fn local(
        &mut self,
        workspace: &SnapshotWorkspace,
        folder: &str,
        directory: &Path,
        budget: &mut Budget,
    ) -> Result<Option<Entry>, &'static str> {
        let target = directory.join("SKILL.md");
        if !workspace.paths.ordinary(directory) || !workspace.paths.ordinary(&target) {
            return Ok(None);
        }
        let stat = match fs::symlink_metadata(&target) {
            Ok(stat) => stat,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(UNREADABLE),
        };
        let signature = metadata(&stat);
        let length = stat.len() as usize;
        let eligible = stat.is_file() && stat.nlink() == 1 && length <= MAX_SKILL_BYTES;
        if !self.verifying && eligible && !budget.charge(2 + length.div_ceil(65536), length) {
            return Err("work-budget");
        }
        for item in signature {
            update(&mut self.observed, folder, &item.to_le_bytes());
        }
        if self.verifying || !eligible {
            return Ok(None);
        }
        let bytes = stable_prefix(&workspace.paths, &target, MAX_SKILL_BYTES).ok_or(CHANGED)?;
        if bytes.len() != length
            || !fs::symlink_metadata(&target).is_ok_and(|after| metadata(&after) == signature)
        {
            return Err(CHANGED);
        }
        Ok(
            relai_read_action::snapshot_skill_fields(folder, &bytes).map(|(name, description)| {
                Entry {
                    source: self.source,
                    folder: folder.to_owned(),
                    name,
                    description,
                }
            }),
        )
    }

    fn extension(
        &mut self,
        workspace: &SnapshotWorkspace,
        folder: &str,
        budget: &mut Budget,
    ) -> Result<Option<Entry>, &'static str> {
        let policy = workspace.extension_policy.as_ref().ok_or(UNREADABLE)?;
        let bytes = Cell::new(0usize);
        let units = Cell::new(0usize);
        let exhausted = Cell::new(false);
        let skill = policy.inspect_catalog_item(folder, &|path| {
            if exhausted.get() || !workspace.paths.state_entry(path) {
                return false;
            }
            let Ok(stat) = fs::symlink_metadata(path) else {
                return false;
            };
            let length = if stat.is_file() {
                stat.len() as usize
            } else {
                0
            };
            if length > 1024 * 1024 {
                return false;
            }
            let next = units.get() + 1 + length.div_ceil(65536);
            if next > UNITS - budget.units || length > BYTES - budget.bytes - bytes.get() {
                exhausted.set(true);
                return false;
            }
            units.set(next);
            bytes.set(bytes.get() + length);
            true
        });
        budget.charge(units.get(), bytes.get());
        if exhausted.get() {
            return Err("work-budget");
        }
        let Some(skill) = skill else {
            update(&mut self.observed, folder, b"unavailable");
            return Ok(None);
        };
        update(&mut self.observed, folder, skill.skill_sha256().as_bytes());
        update(
            &mut self.observed,
            skill.name(),
            skill.description().as_bytes(),
        );
        Ok(Some(Entry {
            source: 1,
            folder: folder.to_owned(),
            name: skill.name().to_owned(),
            description: json!(skill.description()),
        }))
    }

    fn run(
        &mut self,
        workspace: &SnapshotWorkspace,
        roots: &[Option<PathBuf>; 3],
        budget: &mut Budget,
    ) -> Result<(), &'static str> {
        let collator = Collator::try_new(locale!("en-US").into(), CollatorOptions::default())
            .map_err(|_| UNREADABLE)?;
        while self.source < SOURCES.len() {
            if !budget.available() || !budget.charge(1, 0) {
                return Err("work-budget");
            }
            if let Some(root) = &roots[self.source] {
                match fs::symlink_metadata(root) {
                    Ok(meta) if !meta.is_dir() => return Err("unsafe-source"),
                    Ok(_) => self.visit_directory(workspace, root, budget, &collator)?,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                    Err(_) => return Err(UNREADABLE),
                }
            }
            if self.verifying {
                if self.observed != self.expected[self.source] {
                    return Err(CHANGED);
                }
            } else {
                self.expected[self.source] = self.observed;
            }
            self.observed = [0; 32];
            self.offset = 0;
            if self.verifying && self.source == self.last {
                break;
            }
            if !self.verifying
                && (self.records.len() == MAX_SKILLS || self.source + 1 == SOURCES.len())
            {
                self.last = self.source;
                self.verifying = true;
                self.source = 0;
            } else {
                self.source += 1;
            }
        }
        Ok(())
    }

    fn visit_directory(
        &mut self,
        workspace: &SnapshotWorkspace,
        root: &Path,
        budget: &mut Budget,
        collator: &CollatorBorrowed<'_>,
    ) -> Result<(), &'static str> {
        let mut dir = workspace
            .paths
            .skill_directory(root, self.source == 1)
            .map_err(|_| "unsafe-source")?;
        if self.offset != 0 {
            #[cfg(target_pointer_width = "64")]
            dir.seek(self.offset).map_err(|_| CHANGED)?;
            #[cfg(not(target_pointer_width = "64"))]
            return Err(UNREADABLE);
        }
        loop {
            if !budget.available() || !budget.charge(1, 0) {
                return Err("work-budget");
            }
            let Some(entry) = dir.next() else { break };
            let entry = entry.map_err(|_| UNREADABLE)?;
            if let Ok(folder) = entry.file_name().to_str() {
                if self.source == 1 && InstalledExtensionPolicy::pending_operation(folder) {
                    return Err("extension-recovery-unverified");
                }
                if !matches!(folder, "." | "..") {
                    let path = root.join(folder);
                    if !budget.charge(1, 0) {
                        return Err("work-budget");
                    }
                    if fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
                        let row = if self.source == 1 {
                            self.extension(workspace, folder, budget)?
                        } else {
                            self.local(workspace, folder, &path, budget)?
                        };
                        if !self.verifying
                            && let Some(row) = row
                        {
                            self.offer(row, collator);
                        }
                    }
                }
            }
            self.offset = entry.offset();
        }
        Ok(())
    }
}

fn iso(time: u64) -> Result<String, SnapshotError> {
    iso_from_epoch_millis(time)
        .map_err(|_| SnapshotError("Skill observation time unavailable.".into()))
}
fn now() -> Result<u64, SnapshotError> {
    epoch_millis().map_err(|_| SnapshotError("Skill observation time unavailable.".into()))
}

pub(super) fn inventory(
    workspace: &SnapshotWorkspace,
    identity: &str,
    request_id: &str,
    progress: Option<&str>,
) -> Result<(Value, Value, Option<String>), SnapshotError> {
    if progress == Some("busy") {
        return Ok((json!([]), json!({
            "complete":false,"resumable":true,"truncated":true,"reason":"busy",
            "next":"Finish another skill scan or retry after its 60-second idle expiry."
        }), None));
    }
    let mut budget = Budget {
        start: Instant::now(),
        units: 0,
        bytes: 0,
    };
    let start = now()?;
    let roots = [
        Some(workspace.root.join(".agents/skills")),
        workspace
            .extension_policy
            .as_ref()
            .map(|policy| policy.root().to_owned()),
        workspace.user_skills_root.clone(),
    ];
    let stamped = roots_stamp(&roots);
    let scope: Hash = Sha256::digest(identity.as_bytes()).into();
    let previous = progress
        .filter(|s| s.len() <= MAX_PROGRESS)
        .and_then(|s| serde_json::from_str::<Scan>(s).ok())
        .filter(|scan| {
            scan.scope == scope
                && scan.source < SOURCES.len()
                && scan.last < SOURCES.len()
                && scan.records.len() <= MAX_SKILLS
                && scan
                    .records
                    .iter()
                    .all(|r| r.source < SOURCES.len() && valid_skill_name(&r.name))
        });
    let mut restart = None;
    let previous = previous.filter(|s| {
        if s.expires <= start {
            restart = Some("expired");
            false
        } else if s.roots != stamped {
            restart = Some(CHANGED);
            false
        } else {
            true
        }
    });
    let resumed = previous.is_some();
    // The public scan identifier is never the private lease/correlation token.
    let mut raw: Hash = Sha256::digest([scope.as_slice(), request_id.as_bytes()].concat()).into();
    raw[6] = (raw[6] & 15) | 64;
    raw[8] = (raw[8] & 63) | 128;
    let id = raw[..16]
        .iter()
        .enumerate()
        .map(|(i, b)| {
            format!(
                "{}{b:02x}",
                if matches!(i, 4 | 6 | 8 | 10) { "-" } else { "" }
            )
        })
        .collect();
    let mut state = previous.unwrap_or_else(|| Scan {
        scope,
        roots: stamped,
        id,
        last: 0,
        started: start,
        expires: 0,
        total_units: 0,
        total_bytes: 0,
        source: 0,
        verifying: false,
        offset: 0,
        observed: [0; 32],
        expected: [[0; 32]; 3],
        records: Vec::new(),
    });
    let result = state.run(workspace, &roots, &mut budget);
    let end = now()?;
    state.total_units = state.total_units.saturating_add(budget.units as u64);
    state.total_bytes = state.total_bytes.saturating_add(budget.bytes as u64);
    let mut reason = result.err();
    if reason == Some("work-budget") && budget.start.elapsed() >= PAGE {
        reason = Some("time-budget");
    }
    if roots_stamp(&roots) != stamped {
        reason = Some(CHANGED);
    }
    let complete = reason.is_none();
    let parked = matches!(reason, Some("work-budget" | "time-budget"));
    let mut discovery = json!({
        "consistency":"sequential-observations","observationStartedAt":iso(state.started)?,
        "observationEndedAt":iso(end)?,"complete":complete,
        "resumable":parked || reason==Some(CHANGED),"truncated":!complete || state.records.len()>=MAX_SKILLS,
        "work":{"units":budget.units,"bytes":budget.bytes,"totalUnits":state.total_units,"totalBytes":state.total_bytes},
    });
    if resumed {
        discovery["resumed"] = json!(true);
    }
    if let Some(value) = restart {
        discovery["restartReason"] = json!(value);
    }
    if state.records.len() == MAX_SKILLS {
        discovery["limit"] = json!(MAX_SKILLS);
    }
    if let Some(value) = reason {
        discovery["reason"] = json!(value);
        discovery["source"] = json!(SOURCES[state.source]);
        discovery["next"] = json!(if parked {
            "Repeat relai_snapshot with the same workspace to continue skill discovery."
        } else {
            "Repeat relai_snapshot after the source is stable or extension recovery completes."
        });
    }
    let next = if parked {
        state.expires = end + LIFETIME;
        discovery["scanId"] = json!(state.id);
        discovery["expiresAt"] = json!(iso(state.expires)?);
        let bytes = serde_json::to_string(&state)
            .map_err(|_| SnapshotError("Invalid inventory state.".into()))?;
        if bytes.len() > MAX_PROGRESS {
            return Err(SnapshotError("Inventory state too large.".into()));
        }
        Some(bytes)
    } else {
        None
    };
    // An unfinished source can still contain an earlier alias. Never release
    // its pending candidates or a lower-priority duplicate before validation.
    let mut rows = Vec::new();
    if complete {
        let collator = Collator::try_new(locale!("en-US").into(), CollatorOptions::default())
            .map_err(|_| SnapshotError("Skill order unavailable.".into()))?;
        state
            .records
            .sort_by(|left, right| collator.compare(&left.name, &right.name));
        rows = state.records.iter().map(Entry::public).collect();
    }
    Ok((Value::Array(rows), discovery, next))
}
