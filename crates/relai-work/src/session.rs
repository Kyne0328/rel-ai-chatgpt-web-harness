//! Narrow owner-authorized manual Work for trusted local transport startup.
//! No listener, path input on the wire, file-grant, Dashboard cookie or Goal authority.
use crate::domain::{
    self as release_work, ConfirmedClose, OwnedBeginLabels, OwnedWorkInvocation, PlanEventFence, PlanFeedback,
    Scope, TerminalActivityFence, WorkChannel,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use subtle::ConstantTimeEq;

mod dashboard;
pub use dashboard::DashboardWorkReader;

const FILE: &str = "durable-state.sqlite";
const MAX_DB_BYTES: u64 = 16 * 1024 * 1024;
const HTTP_IDENTITY: &str = concat!(
    r#"{"authMode":"static_bearer","authorizationPolicy":{"capabilities":["repository:read","repository:write","command:execute","process:manage","computer:control","git:publish"],"#,
    r#""kind":"local_admin","version":1,"workspaces":["*"]},"clientId":"secure-tunnel","scopes":["mcp"]}"#
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkFault {
    CopyUnavailable,
    InvalidRequest,
    Unauthorized,
    WorkUnavailable,
    WorkAlreadySelected,
    Domain(release_work::Fault),
}
impl WorkFault {
    pub fn code(self) -> &'static str {
        match self {
            Self::CopyUnavailable => "TASK_HISTORY_UNAVAILABLE",
            Self::InvalidRequest => "INVALID_TASK_INPUT",
            Self::Unauthorized => "AUTHORIZATION_DENIED",
            Self::WorkUnavailable => "TASK_NOT_FOUND",
            Self::WorkAlreadySelected => "WORK_ATTACHMENT_OCCUPIED",
            Self::Domain(reason) => reason.code(),
        }
    }
}
impl From<io::Error> for WorkFault {
    fn from(_: io::Error) -> Self {
        Self::CopyUnavailable
    }
}
impl From<rusqlite::Error> for WorkFault {
    fn from(_: rusqlite::Error) -> Self {
        Self::CopyUnavailable
    }
}
impl From<release_work::Fault> for WorkFault {
    fn from(value: release_work::Fault) -> Self {
        Self::Domain(value)
    }
}
type Result<T> = std::result::Result<T, WorkFault>;

#[derive(PartialEq, Eq)]
struct Identity(u64, u64);
impl Identity {
    fn of(m: &Metadata) -> Self {
        Self(m.dev(), m.ino())
    }
}

#[derive(PartialEq, Eq)]
struct SourceStamp(Identity, u64, i64, i64, i64, i64);
impl SourceStamp {
    fn of(m: &Metadata) -> Self {
        Self(
            Identity::of(m),
            m.len(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec(),
        )
    }
}

fn private(meta: &Metadata, directory: bool) -> bool {
    // SAFETY: geteuid has no arguments and returns the effective local UID.
    meta.uid() == unsafe { libc::geteuid() }
        && if directory {
            meta.is_dir() && meta.mode() & 0o777 == 0o700
        } else {
            meta.is_file()
                && meta.mode() & 0o777 == 0o600
                && meta.nlink() == 1
                && (100..=MAX_DB_BYTES).contains(&meta.len())
        }
}

fn canonical(path: &Path) -> bool {
    path.is_absolute()
        && path
            .components()
            .all(|p| matches!(p, Component::RootDir | Component::Normal(_)))
        && fs::canonicalize(path).is_ok_and(|p| p == path)
}

fn quiet_file(path: &Path) -> Result<Metadata> {
    if !canonical(path) {
        return Err(WorkFault::CopyUnavailable);
    }
    let meta = fs::symlink_metadata(path)?;
    if !private(&meta, false) {
        return Err(WorkFault::CopyUnavailable);
    }
    let parent = path.parent().ok_or(WorkFault::CopyUnavailable)?;
    let file = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(WorkFault::CopyUnavailable)?;
    for ending in ["-wal", "-shm", "-journal"] {
        match fs::symlink_metadata(parent.join(format!("{file}{ending}"))) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            _ => return Err(WorkFault::CopyUnavailable),
        }
    }
    Ok(meta)
}

fn private_dir(path: &Path) -> Result<Metadata> {
    let m = fs::symlink_metadata(path)?;
    if !canonical(path) || !private(&m, true) {
        return Err(WorkFault::CopyUnavailable);
    }
    Ok(m)
}

fn ready_header(file: &File) -> Result<()> {
    let mut header = [0; 20];
    file.read_exact_at(&mut header, 0)?;
    if &header[..16] != b"SQLite format 3\0" || header[18..20] != [1, 1] {
        return Err(WorkFault::CopyUnavailable);
    }
    Ok(())
}

fn open_sqlite(path: &Path, read_only: bool) -> Result<Connection> {
    let mode = if read_only {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    };
    let db = Connection::open_with_flags(path, mode | OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    db.busy_timeout(Duration::from_millis(350))?;
    db.pragma_update(None, "trusted_schema", false)?;
    let journal: String = db.pragma_query_value(None, "journal_mode", |r| r.get(0))?;
    if journal != "delete" {
        return Err(WorkFault::CopyUnavailable);
    }
    for (key, expected) in [("schema_version", "2"), ("extension_schema_version", "6")] {
        let value: String =
            db.query_row("SELECT value FROM state_meta WHERE key=?", [key], |r| {
                r.get(0)
            })?;
        if value != expected {
            return Err(WorkFault::CopyUnavailable);
        }
    }
    let count: u64 = db.query_row(
        "SELECT COUNT(*) FROM sqlite_schema WHERE type='table' AND name IN
            ('task_history','task_history_summaries','state_meta')",
        [],
        |r| r.get(0),
    )?;
    if count != 3 {
        return Err(WorkFault::CopyUnavailable);
    }
    if !read_only {
        let page_size: u64 = db.pragma_query_value(None, "page_size", |r| r.get(0))?;
        let page_count: u64 = db.pragma_query_value(None, "page_count", |r| r.get(0))?;
        if !(512..=65536).contains(&page_size)
            || !page_size.is_power_of_two()
            || page_count > MAX_DB_BYTES / page_size
        {
            return Err(WorkFault::CopyUnavailable);
        }
        db.pragma_update(None, "max_page_count", MAX_DB_BYTES / page_size)?;
    }
    Ok(db)
}

struct Grant {
    digest: [u8; 32],
    work: Option<String>,
    attachment: Attachment,
}

struct Pinned {
    dir: PathBuf,
    directory: File,
    file: File,
    db: Connection,
    http: Option<Grant>,
}

impl Pinned {
    fn verify(&self) -> Result<()> {
        let m = private_dir(&self.dir)?;
        let file = self.dir.join(FILE);
        if Identity::of(&m) != Identity::of(&self.directory.metadata()?)
            || Identity::of(&quiet_file(&file)?) != Identity::of(&self.file.metadata()?)
        {
            return Err(WorkFault::CopyUnavailable);
        }
        ready_header(&self.file)
    }
}

pub struct OwnedWorkCopy(Arc<Mutex<Pinned>>);

impl OwnedWorkCopy {
    /// Create an app-owned standalone work copy from a closed trusted
    /// release snapshot. The destination must not already exist. This never
    /// opens the supplied source for writing or registers an ambient profile.
    pub fn create_from_closed(source_db: &Path, fresh_private_dir: &Path) -> Result<Self> {
        let source_parent = source_db.parent().ok_or(WorkFault::CopyUnavailable)?;
        let dest_parent = fresh_private_dir
            .parent()
            .ok_or(WorkFault::CopyUnavailable)?;
        let dest_name = fresh_private_dir
            .file_name()
            .ok_or(WorkFault::CopyUnavailable)?;
        if !fresh_private_dir.is_absolute()
            || dest_parent.join(dest_name) != fresh_private_dir
            || !matches!(fs::symlink_metadata(fresh_private_dir),Err(e) if e.kind()==io::ErrorKind::NotFound)
        {
            return Err(WorkFault::CopyUnavailable);
        }
        let source_parent_id = Identity::of(&private_dir(source_parent)?);
        let dest_parent_id = Identity::of(&private_dir(dest_parent)?);
        let expected = SourceStamp::of(&quiet_file(source_db)?);
        let mut source = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(source_db)?;
        if expected != SourceStamp::of(&source.metadata()?) {
            return Err(WorkFault::CopyUnavailable);
        }
        ready_header(&source)?;
        drop(open_sqlite(source_db, true)?);
        let mut bytes = Vec::new();
        Read::by_ref(&mut source)
            .take(MAX_DB_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 != expected.1
            || expected != SourceStamp::of(&source.metadata()?)
            || expected != SourceStamp::of(&quiet_file(source_db)?)
            || source_parent_id != Identity::of(&private_dir(source_parent)?)
            || dest_parent_id != Identity::of(&private_dir(dest_parent)?)
        {
            return Err(WorkFault::CopyUnavailable);
        }

        fs::DirBuilder::new()
            .mode(0o700)
            .create(fresh_private_dir)?;
        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(fresh_private_dir)?;
        if Identity::of(&directory.metadata()?) != Identity::of(&private_dir(fresh_private_dir)?)
            || dest_parent_id != Identity::of(&private_dir(dest_parent)?)
        {
            return Err(WorkFault::CopyUnavailable);
        }
        let file_path = fresh_private_dir.join(FILE);
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&file_path)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        if Identity::of(&quiet_file(&file_path)?) != Identity::of(&file.metadata()?) {
            return Err(WorkFault::CopyUnavailable);
        }
        let db = open_sqlite(&file_path, false)?;
        let pinned = Pinned {
            dir: fresh_private_dir.to_owned(),
            directory,
            file,
            db,
            http: None,
        };
        pinned.verify()?;
        Ok(Self(Arc::new(Mutex::new(pinned))))
    }
}

fn v4() -> Result<String> {
    let mut bytes = [0_u8; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let mut out = String::with_capacity(36);
    for (i, b) in bytes.into_iter().enumerate() {
        use std::fmt::Write as _;
        if matches!(i, 4 | 6 | 8 | 10) {
            out.push('-');
        }
        write!(&mut out, "{b:02x}").map_err(|_| WorkFault::CopyUnavailable)?;
    }
    Ok(out)
}

fn digest(value: &str) -> [u8; 32] {
    Sha256::digest(value.as_bytes()).into()
}
fn fingerprint(value: &str) -> String {
    URL_SAFE_NO_PAD.encode(digest(value))
}
fn admitted(copy: &Arc<Mutex<Pinned>>) -> Result<MutexGuard<'_, Pinned>> {
    let s = copy.lock().map_err(|_| WorkFault::CopyUnavailable)?;
    s.verify()?;
    Ok(s)
}

// This optional metadata only recognizes an exact retry of a request
// *already admitted* in one live actor. It is never a principal, stored
// chat link, general conversation key or authorization scope.
#[derive(Clone, Copy)]
struct BeginKey([u8; 32]);

impl BeginKey {
    fn from_request(args: &Value, hint: Option<&str>) -> Option<Self> {
        if args["action"] != "begin"
            || !["title", "objective"]
                .iter()
                .any(|k| args[*k].as_str().is_some_and(|s| !s.trim().is_empty()))
        {
            return None;
        }
        let hint = hint.map(relai_config_domain::config::trim).filter(|s| {
            (1..=200).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
        })?;
        let encoded = serde_json::to_vec(args).ok()?;
        let mut digest = Sha256::new();
        digest.update(b"relai-owned-begin-retry-v1\0");
        digest.update(hint.as_bytes());
        digest.update(b"\0");
        digest.update(encoded);
        Some(Self(digest.finalize().into()))
    }

    fn matches(self, other: Self) -> bool {
        bool::from(self.0.ct_eq(&other.0))
    }
}

#[derive(Default)]
struct Attachment {
    feedback: PlanFeedback,
    begin_key: Option<BeginKey>,
    // Only digests of labels admitted in this attachment; never an old Work
    // ID lookup or an alternate scope. A delayed Begin cannot recycle them.
    prior_labels: Vec<OwnedBeginLabels>,
    plan_events: Option<PlanEventFence>,
    terminal_events: Option<TerminalActivityFence>,
}

struct Selection {
    id: String,
    key: Option<BeginKey>,
    labels: OwnedBeginLabels,
    event_recorder: bool,
}

struct Dispatched {
    reply: Value,
    closure: Option<ConfirmedClose>,
    selection: Option<Selection>,
    plan_events: Option<PlanEventFence>,
    terminal_events: Option<TerminalActivityFence>,
}

impl Attachment {
    fn settle(
        &mut self,
        work: &mut Option<String>,
        args: &Value,
        result: &Result<Dispatched>,
        event_recorder: bool,
    ) {
        let successful = result.as_ref().ok();
        if let Some(selected) = successful.and_then(|r| r.selection.as_ref()) {
            *work = Some(selected.id.clone());
            self.begin_key = selected.key;
            self.prior_labels.push(selected.labels);
            self.feedback = PlanFeedback::default();
            self.plan_events = selected.event_recorder.then(PlanEventFence::empty);
            self.terminal_events = None;
        } else if args["action"] != "begin" {
            if !event_recorder && args["action"] == "plan" && successful.is_some() {
                // The public library path does not write selected Activity.
                // Never keep a positive partial fence after it changed Work.
                self.plan_events = None;
            }
            if let Some(fence) = successful.and_then(|r| r.plan_events) {
                self.plan_events = Some(fence);
            }
            // Context only records its own actual read event. It cannot settle,
            // replace, or erase a previous verified Plan/terminal bridge receipt.
            if args["action"] == "context" {
                return;
            }
            if matches!(
                args["action"].as_str(),
                Some("finish" | "complete" | "cancel")
            ) && successful.is_some_and(|r| {
                r.reply["ok"] == true
                    && r.reply["work_id"].as_str() == work.as_deref()
                    && (r.reply["completionKnown"] == true || r.reply["status"] == "cancelled")
            }) {
                self.plan_events = None;
                // No archive admission. Only the first actual owned terminal
                // transaction can seal the still-selected read. A true retry
                // retains the exact seal but can never mint another one.
                if let Some(response) = successful.filter(|r| r.reply["duplicate"] == false) {
                    self.terminal_events = response.terminal_events;
                }
            }
            self.feedback.observe(
                work.as_deref(),
                args,
                successful.map(|r| &r.reply),
                successful.and_then(|r| r.closure.as_ref()),
            );
        }
    }
}

fn dispatch(
    db: &mut Connection,
    owner: &str,
    current: Option<&str>,
    held: &Attachment,
    args: &Value,
    channel: WorkChannel,
    hint: Option<&str>,
    event_recorder: bool,
) -> Result<Dispatched> {
    let action = args["action"].as_str().ok_or(WorkFault::InvalidRequest)?;
    if action == "begin" {
        if args.get("work_id").is_some() {
            return Err(WorkFault::InvalidRequest);
        }
        let presented_key = BeginKey::from_request(args, hint);
        let (id, reply, labels) = if let Some(id) = current {
            let scope = Scope::projectless(owner, id)?;
            if held
                .begin_key
                .zip(presented_key)
                .is_some_and(|(prior, offered)| prior.matches(offered))
            {
                // Exact replay may recover only a still-active earlier reply.
                // A failed recovery never falls through to minting another ID.
                return Ok(Dispatched {
                    reply: release_work::recover_owned_begin(db, &scope, args, &held.feedback)?,
                    closure: None,
                    selection: None,
                    plan_events: None,
                    terminal_events: None,
                });
            }
            if !held.feedback.has_confirmed_close() {
                return Err(WorkFault::WorkAlreadySelected);
            }
            let next_id = v4()?;
            let next = Scope::projectless(owner, &next_id)?;
            let (reply, labels) = release_work::begin_owned_next(
                db,
                &next,
                args,
                &scope,
                &held.feedback,
                &held.prior_labels,
            )?
            .ok_or(WorkFault::WorkAlreadySelected)?;
            (next_id, reply, labels)
        } else {
            let id = v4()?;
            let scope = Scope::projectless(owner, &id)?;
            let (reply, labels) = release_work::begin_owned(db, &scope, args)?;
            (id, reply, labels)
        };
        return Ok(Dispatched {
            reply,
            closure: None,
            selection: Some(Selection {
                id,
                key: presented_key,
                labels,
                event_recorder,
            }),
            plan_events: None,
            terminal_events: None,
        });
    }
    if !matches!(
        action,
        "status" | "context" | "plan" | "finish" | "complete" | "cancel"
    ) {
        return Err(WorkFault::InvalidRequest);
    }
    let id = current
        .filter(|id| args["work_id"].as_str() == Some(*id))
        .ok_or(WorkFault::WorkUnavailable)?;
    let scope = Scope::projectless(owner, id)?;
    if action == "context" {
        if !event_recorder {
            return Err(WorkFault::InvalidRequest);
        }
        let fence = held
            .plan_events
            .as_ref()
            .ok_or(WorkFault::WorkUnavailable)?;
        let (reply, fence) = release_work::context_owned(
            db,
            &scope,
            args,
            fence,
            OwnedWorkInvocation::start(v4()?)?,
        )?;
        return Ok(Dispatched {
            reply,
            closure: None,
            selection: None,
            plan_events: Some(fence),
            terminal_events: None,
        });
    }
    let (reply, closure, plan_events, terminal_events) = if matches!(action, "status" | "plan") {
        let activity = if action == "plan" && event_recorder {
            held.plan_events
                .as_ref()
                .map(|fence| -> Result<_> { Ok((fence, OwnedWorkInvocation::start(v4()?)?)) })
                .transpose()?
        } else {
            None
        };
        let (reply, committed) =
            release_work::call_owned(db, &scope, args, channel, &held.feedback, activity)?;
        (reply, None, committed, None)
    } else {
        let activity = if event_recorder {
            held.plan_events
                .as_ref()
                .map(|fence| -> Result<_> { Ok((fence, OwnedWorkInvocation::start(v4()?)?)) })
                .transpose()?
        } else {
            None
        };
        let (reply, closure, terminal) = release_work::close_owned(db, &scope, args, activity)?;
        (reply, closure, None, terminal)
    };
    Ok(Dispatched {
        reply,
        closure,
        selection: None,
        plan_events,
        terminal_events,
    })
}

pub struct StdioWork {
    copy: Arc<Mutex<Pinned>>,
    owner: String,
    work: Option<String>,
    attachment: Attachment,
}
impl StdioWork {
    /// Trust must already come from the process's explicit owner-selected
    /// local stdio transport. Client envelope fields cannot set this identity.
    pub fn attach(copy: &OwnedWorkCopy) -> Result<Self> {
        drop(admitted(&copy.0)?);
        let session = v4()?;
        let owner = fingerprint(&format!(
            r#"{{"authMode":"local_session","clientId":"stdio:{session}"}}"#
        ));
        Ok(Self {
            copy: Arc::clone(&copy.0),
            owner,
            work: None,
            attachment: Attachment::default(),
        })
    }

    pub fn call(&mut self, args: &Value) -> Result<Value> {
        self.call_scoped(args, None, false)
    }

    /// Equivalent scoped MCP call, tracking only events produced by this attachment.
    pub fn call_wire(&mut self, args: &Value, hint: Option<&str>) -> Result<Value> {
        self.call_scoped(args, hint, true)
    }

    fn call_scoped(
        &mut self,
        args: &Value,
        hint: Option<&str>,
        event_recorder: bool,
    ) -> Result<Value> {
        let mut s = admitted(&self.copy)?;
        let result = dispatch(
            &mut s.db,
            &self.owner,
            self.work.as_deref(),
            &self.attachment,
            args,
            WorkChannel::LocalStdio,
            hint,
            event_recorder,
        );
        s.verify()?;
        self.attachment
            .settle(&mut self.work, args, &result, event_recorder);
        result.map(|value| value.reply)
    }

    /// Resume inspection of exactly this retained Work; never start or mutate it.
    pub fn resume_exact(&mut self, work_id: &str) -> Result<Value> {
        self.call(&json!({"action":"status","work_id":work_id,"detail":"compact"}))
    }
}

pub struct LoopbackWork {
    copy: Arc<Mutex<Pinned>>,
    expected: [u8; 32],
}
impl LoopbackWork {
    /// Called only by trusted loopback startup. An existing MCP/file bearer
    /// cannot stand in for the independent Work bearer.
    pub fn attach(
        copy: &OwnedWorkCopy,
        work_bearer: &str,
        mcp_bearer: Option<&str>,
        file_bearer: Option<&str>,
    ) -> Result<Self> {
        let valid =
            |s: &str| (32..=256).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_graphic());
        if !valid(work_bearer)
            || [mcp_bearer, file_bearer]
                .into_iter()
                .flatten()
                .any(|s| bool::from(digest(s).ct_eq(&digest(work_bearer))))
        {
            return Err(WorkFault::Unauthorized);
        }
        let expected = digest(work_bearer);
        let mut s = admitted(&copy.0)?;
        match s.http.as_ref() {
            Some(existing) if !bool::from(existing.digest.ct_eq(&expected)) => {
                return Err(WorkFault::Unauthorized);
            }
            Some(_) => (),
            None => {
                s.http = Some(Grant {
                    digest: expected,
                    work: None,
                    attachment: Attachment::default(),
                })
            }
        }
        Ok(Self {
            copy: Arc::clone(&copy.0),
            expected,
        })
    }

    /// Header admission for the existing HTTP dispatcher, including listing
    /// availability. This yields no owner identity or database capability.
    pub fn authorizes(&self, presented_work_bearer: &str) -> bool {
        (32..=256).contains(&presented_work_bearer.len())
            && bool::from(self.expected.ct_eq(&digest(presented_work_bearer)))
    }

    pub fn call(&self, presented_work_bearer: &str, args: &Value) -> Result<Value> {
        self.call_scoped(presented_work_bearer, args, None, false)
    }

    /// Equivalent scoped MCP call with its independent bearer and event tracking.
    pub fn call_wire(
        &self,
        presented_work_bearer: &str,
        args: &Value,
        hint: Option<&str>,
    ) -> Result<Value> {
        self.call_scoped(presented_work_bearer, args, hint, true)
    }

    fn call_scoped(
        &self,
        presented_work_bearer: &str,
        args: &Value,
        hint: Option<&str>,
        event_recorder: bool,
    ) -> Result<Value> {
        if !self.authorizes(presented_work_bearer) {
            return Err(WorkFault::Unauthorized);
        }
        let mut s = admitted(&self.copy)?;
        let mut grant = s.http.take().ok_or(WorkFault::Unauthorized)?;
        let owns = bool::from(grant.digest.ct_eq(&self.expected));
        let result = if owns {
            dispatch(
                &mut s.db,
                &fingerprint(HTTP_IDENTITY),
                grant.work.as_deref(),
                &grant.attachment,
                args,
                WorkChannel::LoopbackConnector,
                hint,
                event_recorder,
            )
        } else {
            Err(WorkFault::Unauthorized)
        };
        let pinned = s.verify();
        if owns && pinned.is_ok() {
            grant
                .attachment
                .settle(&mut grant.work, args, &result, event_recorder);
        }
        s.http = Some(grant);
        pinned?;
        result.map(|value| value.reply)
    }

    pub fn resume_exact(&self, presented_work_bearer: &str, work_id: &str) -> Result<Value> {
        self.call(
            presented_work_bearer,
            &json!({"action":"status","work_id":work_id,"detail":"compact"}),
        )
    }
}

/// Narrow tool registration for the 2026-07-28 release dispatcher. This does
/// not itself expose a tool, grant a scope, or implement protocol transport.
pub fn tool() -> Value {
    let states =
        json!({"type":"string","enum":["pending","in_progress","completed","blocked","skipped"]});
    let step = json!({"type":"object","properties":{
        "id":{"type":"string","minLength":1,"maxLength":80},"title":{"type":"string","minLength":1,"maxLength":300},
        "status":states,"detail":{"type":"string","maxLength":500}
    },"required":["title","status"],"additionalProperties":false});
    let steps = json!({"type":"array","minItems":1,"maxItems":50,"items":step});
    let patch = json!({"type":"object","properties":{
        "id":{"type":"string","minLength":1,"maxLength":80},"status":states,"detail":{"type":"string","maxLength":500}
    },"required":["id","status"],"additionalProperties":false});
    let branch = |action: &str, mut fields: Value, needs: &[&str]| {
        fields["action"] = json!({"const":action});
        fields["workspace"] = json!({"type":"string","enum":[""]});
        if action != "begin" {
            fields["work_id"] = json!({"type":"string","minLength":1,"maxLength":200});
        }
        let required = std::iter::once("action")
            .chain(needs.iter().copied())
            .collect::<Vec<_>>();
        json!({"type":"object","properties":fields,"required":required,"additionalProperties":false})
    };
    let finish =
        json!({"summary":{"type":"string","minLength":1,"maxLength":2000},"taskProgress":patch});
    json!({"name":"relai_work","title":"Work Session",
    "description":"Begin and manually track or close the authorized local projectless Work session. Context reads only the explicitly selected live projectless Work and records that actual operation, without bootstrap. Compact status accepts maxResponseBytes for selected waiting, completed or cancelled Work. An exact Begin retry can recover the same active Work in this attachment when the same optional openai/session metadata hint is present. After a locally confirmed Finish or Cancel, an explicitly different named Begin can select the next Work in the same attachment. The previous Work is not editable or selectable here afterward. Optional contextSummary at Begin is saved as a bounded handoff for the same Work’s compact status; do not include secrets or transcripts. Compact operation pagination is available only for this Work-only attachment, which does not run or import operations. Cannot retrieve retained operation bodies, execute a step, monitor a Goal, or stop a process.",
    "inputSchema":{"type":"object","oneOf":[
        branch("begin",json!({"title":{"type":"string","minLength":1,"maxLength":100},"objective":{"type":"string","minLength":1,"maxLength":500},
            "mode":{"type":"string","enum":["normal"]},"goal":{"const":false},
            "contextSummary":{"type":"string","maxLength":3000,"description":"Optional short local handoff. Do not include secrets or a conversation transcript."},
            "bootstrap":{"type":"string","enum":["none","compact","full"]},"steps":steps}),&[]),
        {"type":"object","properties":{
            "action":{"const":"context"},
            "work_id":{"type":"string","minLength":1,"maxLength":200},
            "bootstrap":{"const":"none"}
        },"required":["action","work_id","bootstrap"],"additionalProperties":false},
        branch("status",json!({"detail":{"type":"string","enum":["compact"]},
            "maxResponseBytes":{"type":"integer","minimum":2048,"maximum":524288,"description":"Bound the selected manual Work status receipt only."},
            "operationLimit":{"type":"integer","minimum":1,"maximum":50},
            "operationCursor":{"type":"string","maxLength":1024,"pattern":"^[A-Za-z0-9_-]*$"},
            "includeResult":{"const":false}}),&["work_id"]),
        branch("plan",json!({"steps":steps}),&["work_id","steps"]),
        branch("finish",finish.clone(),&["work_id","summary"]),
        branch("complete",finish,&["work_id","summary"]),
        branch("cancel",json!({"reason":{"type":"string","maxLength":500}}),&["work_id"]),
    ]}})
}

#[cfg(test)]
mod begin_key_tests {
    use super::*;
    #[test]
    fn replay_key_requires_same_valid_hint_and_same_semantic_request_object() {
        let a = json!({"action":"begin","title":"Local notes","steps":[{"title":"Review notes","status":"pending"}]});
        let b = json!({"steps":[{"status":"pending","title":"Review notes"}],"title":"Local notes","action":"begin"});
        let chosen = BeginKey::from_request(&a, Some("opaque-local-id")).unwrap();
        assert!(chosen.matches(BeginKey::from_request(&b, Some("opaque-local-id")).unwrap()));
        assert!(!chosen.matches(BeginKey::from_request(&a, Some("different-id")).unwrap()));
        let mut mismatch = b;
        mismatch["contextSummary"] = json!("a different current handoff");
        assert!(
            !chosen.matches(BeginKey::from_request(&mismatch, Some("opaque-local-id")).unwrap())
        );
        for invalid in [
            None,
            Some(""),
            Some(" "),
            Some("https://example.invalid/id"),
        ] {
            assert!(BeginKey::from_request(&a, invalid).is_none());
        }
        assert!(
            BeginKey::from_request(
                &json!({"action":"plan","title":"Local notes"}),
                Some("opaque-local-id")
            )
            .is_none()
        );
    }
}
