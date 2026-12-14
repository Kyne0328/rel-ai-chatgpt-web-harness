//! The lifecycle manager owns process identity and serializes both log writers
//! until the canonical reader exits. Only this action selects and decodes bytes.
//! No file paths, offsets or alleged output supplied by the host are trusted.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use relai_config_domain::storage::{existing, owned_directory_at, stamp};
use std::{
    ffi::{CStr, CString},
    fs::{File, Metadata},
    os::unix::fs::{FileExt, MetadataExt},
};

const STALE: &str = "PROCESS_READ_UNAVAILABLE";
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;
const MAX_BYTES: u64 = 1024 * 1024;

pub(super) struct ProcessRead {
    scope: ProcessScope,
    process_id: String,
    stdout_offset: f64,
    stderr_offset: f64,
    max_bytes: u64,
    metadata: bool,
    revision: Option<String>,
}

impl ProcessRead {
    // Stop shares the descriptor and stream fences, not a second public
    // call. It always returns the last 8 KiB from each retained log.
    pub(super) fn stop_tails(scope: ProcessScope, record: &Fact) -> Self {
        const TAIL: u64 = 8192;
        Self {
            scope,
            process_id: record.process_id.clone(),
            stdout_offset: record.stdout_bytes.saturating_sub(TAIL) as f64,
            stderr_offset: record.stderr_bytes.saturating_sub(TAIL) as f64,
            max_bytes: TAIL,
            metadata: false,
            revision: None,
        }
    }

    pub(super) fn parse(
        args: &Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
        connector: bool,
    ) -> Result<Self, &'static str> {
        if args.get("action").and_then(Value::as_str) != Some("read")
            || args.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "action"
                        | "workspace"
                        | "work_id"
                        | "independent"
                        | "processId"
                        | "stdoutOffset"
                        | "stderrOffset"
                        | "maxBytes"
                        | "includeMetadata"
                        | "metadataRevision"
                )
            })
        {
            return Err(INVALID);
        }
        let scope = ProcessScope::parse(args, principal, aliases, connector)?;
        let id = args
            .get("processId")
            .and_then(Value::as_str)
            .ok_or(INVALID)?;
        if !(1..=200).contains(&id.encode_utf16().count()) {
            return Err(INVALID);
        }
        let number = |key: &str, default: f64| {
            args.get(key).map_or(Ok(default), |v| {
                v.as_f64()
                    .filter(|n| n.is_finite() && *n >= 0.0)
                    .ok_or(INVALID)
            })
        };
        let max = number("maxBytes", 65536.0)?;
        if !(1000.0..=MAX_BYTES as f64).contains(&max) {
            return Err(INVALID);
        }
        let revision = args
            .get("metadataRevision")
            .map(|v| {
                v.as_str()
                    .filter(|s| (1..=100).contains(&s.encode_utf16().count()))
                    .map(str::to_owned)
                    .ok_or(INVALID)
            })
            .transpose()?;
        Ok(Self {
            scope,
            process_id: trim(id).to_owned(),
            stdout_offset: number("stdoutOffset", 0.0)?,
            stderr_offset: number("stderrOffset", 0.0)?,
            max_bytes: max.floor() as u64,
            metadata: args
                .get("includeMetadata")
                .map_or(Ok(true), |v| v.as_bool().ok_or(INVALID))?,
            revision,
        })
    }

    pub(super) fn call(&self, state: &File, observed: Roster) -> ActionResult {
        let Roster { header, rows } = observed;
        let alias = self.scope.authorized_workspace(&header)?;
        let [record] = rows.as_slice() else {
            return Err(STALE);
        };
        if record.process_id != self.process_id || phase(&record.status).is_none() {
            return Err(STALE);
        }
        self.scope.admit_record(record, alias)?;
        // Read attribution is workspace/principal scoped. Work changes do not
        // transfer control of a process or require that its creating Work match.
        let suffix = self.process_id.strip_prefix("proc_").ok_or(INVALID)?;
        if !(20..=160).contains(&suffix.len())
            || !suffix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(INVALID);
        }
        let id = CString::new(self.process_id.as_str()).map_err(|_| INVALID)?;
        header.fresh().map_err(|_| STALE)?;
        let root = owned_directory_at(state, c"processes").map_err(|_| STALE)?;
        let directory = owned_directory_at(&root, &id).map_err(|_| STALE)?;
        let stdout = Stream::pin(
            &directory,
            c"stdout.log",
            record.stdout_bytes,
            record.stdout_start_offset,
        )?;
        let stderr = Stream::pin(
            &directory,
            c"stderr.log",
            record.stderr_bytes,
            record.stderr_start_offset,
        )?;
        let mut reply = if self.metadata
            && self.revision.as_deref() != Some(record.metadata_revision.as_str())
        {
            record.public(self.scope.connector)
        } else {
            json!({"ok":!matches!(record.status.as_str(),"failed"|"orphaned"),"processId":record.process_id,
                "status":record.status,"metadataRevision":record.metadata_revision})
        };
        reply["stdout"] = stdout.window(self.stdout_offset, self.max_bytes)?;
        reply["stderr"] = stderr.window(self.stderr_offset, self.max_bytes)?;
        // Both streams, both directory identities and the owner state fence
        // cover both reads. Never disclose one stream after the other changed.
        let current_root = owned_directory_at(state, c"processes").map_err(|_| STALE)?;
        let current = owned_directory_at(&current_root, &id).map_err(|_| STALE)?;
        for (held, live) in [(&root, &current_root), (&directory, &current)] {
            let a = held.metadata().map_err(|_| STALE)?;
            let b = live.metadata().map_err(|_| STALE)?;
            if (a.dev(), a.ino()) != (b.dev(), b.ino()) {
                return Err(STALE);
            }
        }
        stdout.verify(&current)?;
        stderr.verify(&current)?;
        header.fresh().map_err(|_| STALE)?;
        Ok(reply)
    }
}

struct Stream {
    name: &'static CStr,
    slot: Option<(File, Metadata)>,
    total: u64,
    retained: u64,
}

impl Stream {
    fn pin(
        dir: &File,
        name: &'static CStr,
        total: u64,
        retained: u64,
    ) -> Result<Self, &'static str> {
        if retained > total || total > MAX_SAFE_INTEGER {
            return Err(STALE);
        }
        let slot = existing(dir, name).map_err(|_| STALE)?;
        Ok(Self {
            name,
            slot,
            total,
            retained,
        })
    }
    fn verify(&self, dir: &File) -> Result<(), &'static str> {
        match (&self.slot, existing(dir, self.name).map_err(|_| STALE)?) {
            (None, None) => Ok(()),
            (Some((fd, start)), Some((_, live)))
                if stamp(&live) == stamp(start)
                    && stamp(&fd.metadata().map_err(|_| STALE)?) == stamp(start) =>
            {
                Ok(())
            }
            _ => Err(STALE),
        }
    }
    fn window(&self, requested: f64, max: u64) -> ActionResult {
        let first = self.retained as f64;
        let total = self.total as f64;
        let mut offset = requested.clamp(first, total);
        let mut bytes = Vec::new();
        if let Some((fd, meta)) = &self.slot {
            let at = (offset - first).min(meta.len() as f64);
            let length = (meta.len() as f64 - at).min(total - offset).min(max as f64);
            // The old positional reader reports an empty, reset window if
            // asked to read at a non-integer file position. A cursor beyond
            // current EOF still gets its normal clamped offset.
            if length > 0.0 && at.fract() != 0.0 {
                offset = first;
            } else if length > 0.0 {
                bytes.resize(length as usize, 0);
                fd.read_exact_at(&mut bytes, at as u64).map_err(|_| STALE)?;
            }
        } else {
            // A prior runtime can retain metadata without its original logs.
            // This is distinct from a replaced, linked or unreadable slot.
            offset = first;
        }
        let next = offset + bytes.len() as f64;
        let mut value = json!({"requestedOffset":requested,"offset":offset,"nextOffset":next,
            "totalBytes":self.total,"retainedFromOffset":self.retained,
            "truncatedBefore":requested<first,"truncated":next<total,"encoding":"utf8"});
        // TextDecoder strips an initial UTF-8 BOM. Node's lossy Buffer
        // fallback instead includes it and preserves the exact original bytes.
        match std::str::from_utf8(&bytes) {
            Ok(text) => value["text"] = json!(text.strip_prefix('\u{feff}').unwrap_or(text)),
            Err(_) => {
                value["text"] = json!(String::from_utf8_lossy(&bytes));
                value["invalidUtf8"] = json!(true);
                value["base64"] = json!(STANDARD.encode(&bytes));
            }
        }
        Ok(value)
    }
}

impl LiveReadProfile {
    pub fn prepare_installed_process_read(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
        connector: bool,
    ) -> Result<InstalledAction, &'static str> {
        let read = ProcessRead::parse(&args, principal, aliases, connector)?;
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope: InstalledPreparedScope {
                workspace_alias: read.scope.workspace.clone(),
                work_id: (!read.scope.work_id.is_empty()).then(|| read.scope.work_id.clone()),
                work_phase: WorkPhase::Host,
                clear_revision: None,
            },
            execute: Box::new(move |_, channel| {
                self.with_verified_state(|state, _, _| {
                    channel.started()?;
                    let observation = channel.process_roster().map_err(|_| STALE)?;
                    read.call(state, observation)
                })
            }),
        }))
    }
}

#[test]
fn process_read_rejects_stream_change_between_read_and_disclosure() {
    use std::fs;
    let temp = tempfile::tempdir().unwrap();
    let parent = File::open(temp.path()).unwrap();
    let path = temp.path().join("stdout.log");
    let absent = Stream::pin(&parent, c"stdout.log", 0, 0).unwrap();
    fs::write(&path, b"abc").unwrap();
    assert_eq!(absent.verify(&parent).unwrap_err(), STALE);
    let before = Stream::pin(&parent, c"stdout.log", 3, 0).unwrap();
    assert_eq!(before.window(0.0, 1000).unwrap()["text"], "abc");
    fs::rename(&path, temp.path().join("former")).unwrap();
    fs::write(&path, b"abc").unwrap();
    assert_eq!(before.verify(&parent).unwrap_err(), STALE);
}
