//! Released Dashboard History read contract over a trusted, closed private state directory.
//! The router must require Dashboard authentication; a tool token alone is not a grant.
//! No automatic profile discovery, live copy, writes, or restore.
mod retained_activity_display;
mod cold_overview;
mod interrupted;
mod retained_validation_notice;
mod retained_plan;
mod ordinary_observation;
mod cancelled_detail;
mod reviewed_handoff;
mod failed_attention;
mod selected_wire;
pub use selected_wire::HistoryReply;
use selected_wire::{EventOrder, Scope as WireScope, canonical_event, session_orders};
mod retained_goal;
pub use retained_goal::DashboardRetainedGoal;
mod task_files;
pub use task_files::DashboardTaskFiles;
#[cfg(target_os = "linux")]
mod committed_selected_row;
#[cfg(target_os = "linux")]
mod committed_diff_dto;
#[cfg(target_os = "linux")]
mod committed_lane;
#[cfg(target_os = "linux")]
mod retained_objects;
#[cfg(target_os = "linux")]
mod retained_git_scope;
#[cfg(target_os = "linux")]
pub use committed_lane::{CommittedSelection, DashboardCommittedDiff};


use crate::history_tasks::redact_display_text;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::LazyLock,
};
use url::Url;

const DB: &str = "durable-state.sqlite";
const INACCESSIBLE: &str = "The closed Dashboard history is unavailable.";
const UNSUPPORTED: &str = "This persisted Dashboard record requires a runtime history projection.";
const CATALOGS: [&str; 4] = [
    "3dfc51fa964e426ec22c9307acac321953f5a2a10b9d13c725b904edec3da073",
    "b1b75cfc42662a1d4a2f9f8a5047239cba51a41d541caca67a37261b8e73c066",
    "4976baddbeaaf8126b034d256ce7f01b88bbaa3c15ebe8d5d7bd68da68e31fc3",
    "0983a38af42e13038ca45c0bd359a5eba221bfc243487cad3988f6b973400e34",
];
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, Eq, PartialEq)]
struct Seal {
    root: (u64, u64, u32),
    file: (u64, u64, u32, u64),
    timestamps: (i64, i64, i64, i64),
}

#[derive(Clone)]
pub struct DashboardHistory {
    directory: PathBuf,
    seal: Seal,
    interruption_enabled: bool,
}

impl DashboardHistory {
    /// The caller has a complete app-owned *closed* directory. An arbitrary
    /// raw main file recovered from a running process is outside this contract:
    /// WAL headers alone cannot prove that its committed data is complete.
    pub fn open_closed_state_dir(root: &Path) -> Result<Self> {
        let seal = seal(root)?;
        let history = Self {
            directory: root.to_owned(),
            seal,
            interruption_enabled: false,
        };
        let db = history.open()?;
        let mut catalog = db
            .prepare("SELECT type,name,tbl_name,coalesce(sql,'') FROM sqlite_schema ORDER BY name")
            .map_err(|_| INACCESSIBLE)?;
        let mut rows = catalog.query([]).map_err(|_| INACCESSIBLE)?;
        let mut hash = Sha256::new();
        while let Some(row) = rows.next().map_err(|_| INACCESSIBLE)? {
            for column in 0..4 {
                let value = row
                    .get_ref(column)
                    .map_err(|_| INACCESSIBLE)?
                    .as_str()
                    .map_err(|_| INACCESSIBLE)?;
                hash.update((value.len() as u64).to_be_bytes());
                hash.update(value.as_bytes());
            }
        }
        if !CATALOGS.contains(&format!("{:x}", hash.finalize()).as_str()) {
            return Err(INACCESSIBLE);
        }
        for (key, expected) in [("schema_version", "2"), ("extension_schema_version", "6")] {
            let actual: String = db
                .query_row("SELECT value FROM state_meta WHERE key=?", [key], |r| {
                    r.get(0)
                })
                .map_err(|_| INACCESSIBLE)?;
            if actual != expected {
                return Err(INACCESSIBLE);
            }
        }
        if db
            .query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0))
            .map_err(|_| INACCESSIBLE)?
            != "ok"
        {
            return Err(INACCESSIBLE);
        }
        if seal_unchanged(&history).is_err() {
            return Err(INACCESSIBLE);
        }
        Ok(history)
    }

    /// Closed retained evidence must not be the active application profile,
    /// an ancestor, or a descendant of it.
    #[cfg(target_os = "linux")]
    pub fn diff_state_is_separate(&self, active: &Path) -> bool {
        active.is_absolute()
            && active.canonicalize().is_ok_and(|resolved| {
                resolved == active
                    && !resolved.starts_with(&self.directory)
                    && !self.directory.starts_with(&resolved)
            })
            && self.still_closed()
    }

    /// Recheck the captured identity and absence of SQLite sidecars without
    /// opening an SQLite connection or upgrading/replacing the copy.
    pub fn still_closed(&self) -> bool {
        seal_unchanged(self).is_ok()
    }

    fn open(&self) -> Result<Connection> {
        seal_unchanged(self)?;
        let mut file = Url::from_file_path(self.directory.join(DB)).map_err(|_| INACCESSIBLE)?;
        file.set_query(Some("immutable=1"));
        let db = Connection::open_with_flags(
            file.as_str(),
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_URI
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(|_| INACCESSIBLE)?;
        db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")
            .map_err(|_| INACCESSIBLE)?;
        Ok(db)
    }

    /// GET dispatch after the outer server has verified Dashboard authorization.
    /// Query parameters are never used to resolve or authorize a state path.
    pub fn get(&self, path: &str, query: Option<&str>) -> Option<(u16, Value)> {
        self.reply(path, query, false)
            .map(|(status, body)| (status, body.into_value()))
    }

    /// Only the already isolated managed cold role may call this, after avoiding
    /// mixed MCP, Work, Goal, Changes and alternate presentation attachments.
    /// Alter only the view on this existing seal; nothing new is opened or granted.
    #[cfg(target_os = "linux")]
    pub fn admit_interrupted_view(&mut self, active_state: &Path, active_config: &Path) -> bool {
        let separate = self.diff_state_is_separate(active_state)
            && active_config.parent().is_some_and(|p| self.diff_state_is_separate(p));
        self.interruption_enabled = separate;
        separate
    }

    fn now_ms() -> Option<i64> {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now().duration_since(UNIX_EPOCH).ok()
            .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
    }

    /// Read only the existing admitted sealed overview page. No reconciliation,
    /// discards, other sources, or broadened History route/pagination semantics.
    pub fn cold_overview_tasks(&self, limit: usize) -> Result<Value> {
        let now = Self::now_ms();
        let db = self.open()?;
        let read = db.unchecked_transaction().map_err(|_| INACCESSIBLE)?;
        let page = task_list(&read, "", limit.clamp(1, 500) as i64, None, now,
            if self.interruption_enabled { now } else { None })?;
        seal_unchanged(self)?;
        Ok(page)
    }

    /// Only the managed Dashboard router's authorized closed session GET,
    /// after the existing Work and separately selected Goal readers declined.
    /// Serialize this directly; a serde_json::Value discards its member order.
    pub fn selected_http_reply(&self, query: Option<&str>) -> Option<(u16, HistoryReply)> {
        self.reply("/api/tasks/session", query, true)
    }

    /// Existing closed task projection, with a strong scope for the Activities
    /// view. Authorize the Dashboard session before calling; never fall
    /// through to another Work/Goal mode or a global audit reader.
    pub fn task_activity_view(&self, query: &str) -> (u16, HistoryReply) {
        let Some(scope) = ActivityViewScope::parse(query) else {
            return error(400, "Retained task activity request is invalid.");
        };
        let result = || -> Result<Option<HistoryReply>> {
            let db = self.open()?;
            let read = db.unchecked_transaction().map_err(|_| INACCESSIBLE)?;
            let answer = selected(
                &read, &self.directory, &scope.task, true, 200, scope.cursor, true,
                Some(&scope.workspace), None, self.interruption_enabled,
            )?;
            seal_unchanged(self)?;
            Ok(answer)
        };
        match result() {
            Ok(Some(answer)) => (200, answer),
            Ok(None) => error(404, "Retained task activity is unavailable for this project."),
            Err(_) => error(503, "Retained task activity is unavailable."),
        }
    }

    fn reply(
        &self,
        path: &str,
        query: Option<&str>,
        preserve_selected_order: bool,
    ) -> Option<(u16, HistoryReply)> {
        if !matches!(path, "/api/tasks/history" | "/api/tasks/session") {
            return None;
        }
        let query = query.unwrap_or_default();
        if query.len() > 16384 {
            return Some(error(400, "History query is too large."));
        }
        let args: Vec<_> = url::form_urlencoded::parse(query.as_bytes()).collect();
        let arg = |name| {
            args.iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_ref())
        };
        let task = arg("task").unwrap_or_default().trim();
        if path == "/api/tasks/session" && task.is_empty() {
            return Some(error(400, "task is required."));
        }
        let work = || -> Result<Option<HistoryReply>> {
            let db = self.open()?;
            let read = db.unchecked_transaction().map_err(|_| INACCESSIBLE)?;
            let workspace = arg("workspace").unwrap_or_default().trim();
            // Existing app query scopes only. An extra name or duplicate is
            // not an opt-in to new projections of the selected task.
            let list = path == "/api/tasks/history";
            let keys: &[&str] = if list { &["workspace","limit","cursor"] }
                else { &["task","activityOnly","activityLimit","activityCursor"] };
            let mut unique = HashSet::new();
            let safe_shape = args.iter().all(|(k,_)| keys.contains(&k.as_ref()) && unique.insert(k.as_ref()));
            let interruption_now = if self.interruption_enabled && safe_shape
                && (!list || !workspace.is_empty()) { Self::now_ms() } else { None };
            // Only the original off-page task deep link, in the existing
            // separately admitted normal managed owner. Keep all alternate
            // query shapes, related routes and the ordinary full trace path.
            if !list && preserve_selected_order && self.interruption_enabled && safe_shape
                && args.len() == 1 && arg("task").is_some()
                && absent(&self.directory, "audit.jsonl") && absent(&self.directory, "audit.jsonl.1")
            {
                let view = match cancelled_detail::get(&read, task)? {
                    Some(view) => Some(view),
                    None => reviewed_handoff::get(&read, task)?,
                };
                if let Some(view) = view {
                    seal_unchanged(self)?;
                    return Ok(Some(view));
                }
            }
            // Existing original selected task or its normal visible-row
            // hydration only. This is not a live/trace/alternate Activity route.
            if !list && preserve_selected_order && self.interruption_enabled && safe_shape
                && (args.len() == 1 || (args.len() == 2 && arg("activityOnly") == Some("1")))
                && absent(&self.directory, "audit.jsonl") && absent(&self.directory, "audit.jsonl.1")
                && let Some(now) = interruption_now
                && let Some(view) = failed_attention::selected(&read, task, arg("activityOnly") == Some("1"), now)?
            {
                seal_unchanged(self)?;
                return Ok(Some(view));
            }
            let out = if list {
                Some(
                    task_list(
                        &read,
                        workspace,
                        limit(arg("limit"), 100),
                        parse_task_cursor(arg("cursor")),
                        None, interruption_now,
                    )?
                    .into(),
                )
            } else {
                selected(
                    &read,
                    &self.directory,
                    task,
                    arg("activityOnly") == Some("1"),
                    limit(arg("activityLimit"), 200),
                    parse_activity_cursor(arg("activityCursor")),
                    preserve_selected_order,
                    None, interruption_now,
                    preserve_selected_order && self.interruption_enabled && safe_shape
                        && arg("activityCursor").is_none_or(|v| parse_activity_cursor(Some(v)).is_some()),
                )?
            };
            seal_unchanged(self)?;
            Ok(out)
        };
        Some(match work() {
            Ok(Some(body)) => (200, body),
            Ok(None) => error(404, "Work session not found."),
            Err(message) => error(503, message),
        })
    }
}

fn error(code: u16, message: &str) -> (u16, HistoryReply) {
    (code, json!({"ok":false,"error":message}).into())
}

fn absent(root: &Path, fixed_name: &str) -> bool {
    matches!(fs::symlink_metadata(root.join(fixed_name)), Err(e) if e.kind()==io::ErrorKind::NotFound)
}

fn seal(root: &Path) -> Result<Seal> {
    let dir = fs::symlink_metadata(root).map_err(|_| INACCESSIBLE)?;
    // SAFETY: geteuid has no arguments or memory preconditions.
    let uid = unsafe { libc::geteuid() };
    if !root.is_absolute()
        || root.canonicalize().map_err(|_| INACCESSIBLE)? != root
        || !dir.is_dir()
        || dir.uid() != uid
        || dir.mode() & 0o077 != 0
        || [
            "durable-state.sqlite-wal",
            "durable-state.sqlite-shm",
            "durable-state.sqlite-journal",
        ]
        .iter()
        .any(|n| !absent(root, n))
    {
        return Err(INACCESSIBLE);
    }
    let mut file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(root.join(DB))
        .map_err(|_| INACCESSIBLE)?;
    let meta = file.metadata().map_err(|_| INACCESSIBLE)?;
    if !meta.is_file()
        || meta.uid() != uid
        || meta.mode() & 0o077 != 0
        || meta.nlink() != 1
        || !(100..=128 * 1024 * 1024).contains(&meta.len())
    {
        return Err(INACCESSIBLE);
    }
    let mut header = [0; 20];
    file.read_exact(&mut header).map_err(|_| INACCESSIBLE)?;
    if &header[..16] != b"SQLite format 3\0" || !matches!(&header[18..20], [1, 1] | [2, 2]) {
        return Err(INACCESSIBLE);
    }
    Ok(Seal {
        root: (dir.dev(), dir.ino(), uid),
        file: (meta.dev(), meta.ino(), uid, meta.len()),
        timestamps: (
            meta.mtime(),
            meta.mtime_nsec(),
            meta.ctime(),
            meta.ctime_nsec(),
        ),
    })
}

fn seal_unchanged(history: &DashboardHistory) -> Result<()> {
    (seal(&history.directory)? == history.seal)
        .then_some(())
        .ok_or(INACCESSIBLE)
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(v) => v.as_f64(),
        Value::Bool(v) => Some(if *v { 1.0 } else { 0.0 }),
        Value::String(v) => parse_number(v),
        _ => None,
    }
    .filter(|n| n.is_finite())
}
fn parse_number(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.is_empty() {
        return Some(0.0);
    }
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        return u64::from_str_radix(hex, 16).ok().map(|n| n as f64);
    }
    text.parse().ok()
}
fn integer(value: &Value) -> Option<i64> {
    number(value).map(|n| n.floor() as i64)
}
fn limit(value: Option<&str>, fallback: i64) -> i64 {
    value
        .and_then(parse_number)
        .filter(|n| !n.is_nan() && *n != 0.0)
        .map(|n| n.floor() as i64)
        .unwrap_or(fallback)
        .clamp(1, 500)
}
fn json_cursor(input: Option<&str>) -> Option<Value> {
    let v = serde_json::from_str::<Value>(input?).ok()?;
    v.is_object().then_some(v)
}
fn parse_task_cursor(input: Option<&str>) -> Option<(i64, String)> {
    let v = json_cursor(input)?;
    let stamp = integer(&v["updatedAtMs"])?;
    let id = v["id"].as_str()?.trim();
    (stamp > 0 && !id.is_empty()).then(|| (stamp, id.to_owned()))
}
fn parse_activity_cursor(input: Option<&str>) -> Option<(String, i64, String, i64)> {
    let v = json_cursor(input)?;
    let timestamp = v["eventTimestamp"].as_str()?;
    let stamp = integer(&v["taskUpdatedAtMs"])?;
    let task = v["taskId"].as_str()?.trim();
    let index = integer(&v["eventIndex"])?;
    (stamp > 0 && !task.is_empty() && index >= 0)
        .then(|| (timestamp.to_owned(), stamp, task.to_owned(), index))
}

type ActivityCursor = (String, i64, String, i64);

struct ActivityViewScope {
    task: String,
    workspace: String,
    cursor: Option<ActivityCursor>,
}

impl ActivityViewScope {
    fn parse(query: &str) -> Option<Self> {
        if query.len() > 4096 {
            return None;
        }
        let mut args = HashMap::new();
        for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
            if !matches!(name.as_ref(), "task" | "activityWorkspace" | "activityOnly" | "activityLimit" | "activityCursor")
                || args.insert(name, value).is_some()
            {
                return None;
            }
        }
        if args.get("activityOnly")?.as_ref() != "1" || args.get("activityLimit")?.as_ref() != "200" {
            return None;
        }
        let task = args.get("task")?;
        let workspace = args.get("activityWorkspace")?;
        let label = |value: &str| !value.is_empty() && value.len() <= 128
            && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
        if !label(task) || !label(workspace) {
            return None;
        }
        let cursor = if let Some(value) = args.get("activityCursor") {
            let parsed = json_cursor(Some(value))?;
            if parsed.as_object()?.len() != 4 {
                return None;
            }
            let cursor = parse_activity_cursor(Some(value))?;
            if cursor.2 != *task || parsed["taskId"].as_str()? != task
                || cursor.0.len() > 128 || cursor.0.chars().any(char::is_control)
            {
                return None;
            }
            Some(cursor)
        } else {
            None
        };
        Some(Self { task: task.to_string(), workspace: workspace.to_string(), cursor })
    }
}

fn task_list(
    db: &Connection,
    workspace: &str,
    limit: i64,
    cursor: Option<(i64, String)>,
    cold_now: Option<i64>,
    interruption_now: Option<i64>,
) -> Result<Value> {
    let mut statement = db.prepare(
        "SELECT id,updated_at_ms,CASE WHEN length(CAST(payload AS BLOB))<=1048576 THEN payload END,
           (SELECT count(*) FROM task_history_events WHERE task_id=task_history_summaries.id)
         FROM task_history_summaries
         WHERE (?1='' OR workspace=?1)
           AND (?2 IS NULL OR updated_at_ms < ?2 OR (updated_at_ms = ?2 AND id > ?3))
         ORDER BY updated_at_ms DESC,id ASC LIMIT ?4"
    ).map_err(|_|INACCESSIBLE)?;
    let mut rows = statement
        .query(params![
            workspace,
            cursor.as_ref().map(|c| c.0),
            cursor.as_ref().map(|c| &c.1),
            limit + 1
        ])
        .map_err(|_| INACCESSIBLE)?;
    let mut tasks = Vec::new();
    let mut next = Value::Null;
    let mut seen = 0;
    while seen < limit {
        let Some(row) = rows.next().map_err(|_| INACCESSIBLE)? else {
            break;
        };
        let id: String = row.get(0).map_err(|_| INACCESSIBLE)?;
        let stamp: i64 = row.get(1).map_err(|_| INACCESSIBLE)?;
        let raw: Option<String> = row.get(2).map_err(|_| INACCESSIBLE)?;
        let count: i64 = row.get(3).map_err(|_| INACCESSIBLE)?;
        seen += 1;
        // Release advances over storage rows, even if a payload was skipped.
        next = json!({"updatedAtMs":stamp,"id":id});
        let raw = raw.ok_or(UNSUPPORTED)?;
        if let Some(mut v) = checked_record(&raw, &id, false)? {
            if v["status"] == "planning" && cold_now.is_some_and(|now| {
                cold_overview::retired_begin_only(db, &raw, &id, count, now)
            }) {
                continue;
            }
            if let Some(now) = interruption_now
                && !supported_status(&text(&v["status"]))
            {
                let exact: Option<Option<String>> = db.query_row(
                    "SELECT CASE WHEN length(CAST(payload AS BLOB))<=262144 THEN payload END
                       FROM task_history WHERE id=?1 AND updated_at_ms=?2",
                    params![id,stamp], |r| r.get(0),
                ).optional().map_err(|_| INACCESSIBLE)?;
                let exact = exact.flatten().ok_or(UNSUPPORTED)?;
                let exact_scope=if workspace.is_empty() {
                    v["workspace"].as_str().filter(|s| !s.is_empty()).ok_or(UNSUPPORTED)?
                } else { workspace };
                if v["status"] == "validation_failed" {
                    v = failed_attention::Projection::admit(db,&exact,&id,Some(exact_scope),stamp,Some(count),now)?.summary();
                } else {
                    let view = interrupted::Projection::admit(db,&exact,&id,Some(exact_scope),Some(count),now)?;
                    view.apply(&mut v,false);
                }
            }
            tasks.push(summary(v, stamp, count)?);
        }
    }
    let more = rows.next().map_err(|_| INACCESSIBLE)?.is_some();
    Ok(json!({"ok":true,"tasks":tasks,"page":{"hasMore":more,"nextCursor":next}}))
}

fn selected(
    db: &Connection,
    root: &Path,
    id: &str,
    activity_only: bool,
    limit: i64,
    cursor: Option<(String, i64, String, i64)>,
    preserve_order: bool,
    expected_workspace: Option<&str>,
    interruption_now: Option<i64>,
    closed_observations: bool,
) -> Result<Option<HistoryReply>> {
    let payload: Option<Option<String>>=db.query_row(
        "SELECT CASE WHEN length(CAST(payload AS BLOB))<=1048576 THEN payload END FROM task_history WHERE id=?",
        [id],|row|row.get(0)).optional().map_err(|_|INACCESSIBLE)?;
    let Some(raw) = payload else {
        return Ok(None);
    };
    let raw = raw.ok_or(UNSUPPORTED)?;
    let Some(mut record) = checked_record(&raw, id, !activity_only && interruption_now.is_none())? else {
        return Ok(None);
    };
    let interruption = if !supported_status(&text(&record["status"])) {
        let now = interruption_now.ok_or(UNSUPPORTED)?;
        let projection=interrupted::Projection::admit(db,&raw,id,expected_workspace,None,now)?;
        projection.apply(&mut record,!activity_only);
        Some(projection)
    } else {
        if !activity_only && interruption_now.is_some() {
            record = checked_record(&raw,id,true)?.ok_or(UNSUPPORTED)?;
        }
        None
    };
    if expected_workspace.is_some_and(|workspace| record["workspace"] != workspace) {
        return Ok(None);
    }
    let status = text(&record["status"]);
    if !supported_status(&status) {
        return Err(UNSUPPORTED);
    }
    let goal: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM state_meta WHERE key=?)",
            [format!("chatgpt_goal:{id}")],
            |r| r.get(0),
        )
        .map_err(|_| INACCESSIBLE)?;
    if goal {
        return Err(UNSUPPORTED);
    }
    let scoped_observation = expected_workspace.is_some() && status == "completed"
        && record["changedFileCount"] == 0 && record["validation"] == "not_required";
    let observation = if activity_only && closed_observations && interruption.is_none()
        && ordinary_observation::indicated(&raw)
    {
        let view = ordinary_observation::Projection::admit(db, &raw, id, expected_workspace)?;
        view.check_cursor(cursor.as_ref(), id)?;
        Some(view)
    } else { None };
    let exact_workspace=interruption.as_ref().map(interrupted::Projection::workspace)
        .or(observation.as_ref().map(ordinary_observation::Projection::workspace))
        .or(expected_workspace);
    let (entries, page) = activity(db, id, limit, cursor, preserve_order, exact_workspace,
        scoped_observation, interruption.as_ref(), observation.as_ref())?;
    if activity_only {
        let (entries, hints): (Vec<_>, Vec<_>) = entries.into_iter().unzip();
        let mut body = json!({"ok":true,"activity":{"entries":entries,"page":page}});
        if let Some(workspace) = expected_workspace {
            body["scope"] = json!({"workspace":workspace,"task":id});
        }
        return Ok(Some(HistoryReply::selected(
            body,
            WireScope::Activity,
            hints,
        )));
    }
    if !absent(root, "audit.jsonl") || !absent(root, "audit.jsonl.1") {
        return Err(UNSUPPORTED);
    }
    let mut record = public_session(record);
    let record_events = record["events"].as_array().expect("normalized event array");
    let record_hints = if preserve_order {
        session_orders(&raw, record_events, id)
    } else {
        Vec::new()
    };
    let mut merged = Vec::<Value>::new();
    let mut hints = Vec::<EventOrder>::new();
    let mut identities = HashMap::<String, usize>::new();
    for (entry, order) in record_events
        .iter()
        .enumerate()
        .map(|(i, event)| (event, record_hints.get(i).copied().unwrap_or_default()))
        .chain(entries.iter().map(|(event, order)| (event, *order)))
    {
        let key = first(entry, &["eventId", "operationId", "id"]);
        if let Some(index) = (!key.is_empty())
            .then(|| identities.get(&key))
            .flatten()
            .copied()
        {
            if let (Some(to), Some(from)) = (merged[index].as_object_mut(), entry.as_object()) {
                to.extend(from.clone());
                hints[index].overlay(order, entry);
            }
        } else {
            if !key.is_empty() {
                identities.insert(key, merged.len());
            }
            merged.push(entry.clone());
            hints.push(order);
        }
    }
    record["events"] = json!(merged);
    Ok(Some(HistoryReply::selected(
        json!({"ok":true,"session":record,"activity":page,"trace":{
            "source":"local_audit","diagnosticOnly":true,"entries":[],"count":0,"limited":false,
            "persistence":{"healthy":true,"pending":0,"retryCount":0,"droppedEntries":0,"lastError":"","lastFailureAt":null}
        }}),
        WireScope::Detail,
        hints,
    )))
}

fn activity(
    db: &Connection,
    id: &str,
    limit: i64,
    cursor: Option<(String, i64, String, i64)>,
    preserve_order: bool,
    expected_workspace: Option<&str>,
    scoped_observation: bool,
    interruption: Option<&interrupted::Projection>,
    observation: Option<&ordinary_observation::Projection>,
) -> Result<(Vec<(Value, EventOrder)>, Value)> {
    let count: i64 = if let Some(workspace) = expected_workspace {
        let (total, strictly_scoped): (i64, i64) = db.query_row(
            "SELECT COUNT(*), COUNT(CASE WHEN workspace=?2 AND session_id=?1 THEN 1 END)
               FROM task_history_events WHERE task_id=?1",
            params![id, workspace],
            |r| Ok((r.get(0)?,r.get(1)?)),
        ).map_err(|_| INACCESSIBLE)?;
        if total != strictly_scoped { return Err(UNSUPPORTED); }
        strictly_scoped
    } else {
        db
        .query_row(
            "SELECT COUNT(*) FROM task_history_events WHERE task_id=?",
            [id],
            |r| r.get(0),
        )
        .map_err(|_| INACCESSIBLE)?
    };
    let mut statement=db.prepare(
        "SELECT workspace,session_id,event_timestamp,task_updated_at_ms,event_index,
            CASE WHEN length(CAST(payload AS BLOB))<=1048576 THEN payload END
         FROM task_history_events WHERE task_id=?1 AND
         (?2 IS NULL OR event_timestamp<?2 OR (event_timestamp=?2 AND task_updated_at_ms<?3)
          OR(event_timestamp=?2 AND task_updated_at_ms=?3 AND task_id>?4)
          OR(event_timestamp=?2 AND task_updated_at_ms=?3 AND task_id=?4 AND event_index<?5))
         ORDER BY event_timestamp DESC,task_updated_at_ms DESC,task_id ASC,event_index DESC LIMIT ?6"
    ).map_err(|_|INACCESSIBLE)?;
    let mut rows = statement
        .query(params![
            id,
            cursor.as_ref().map(|c| &c.0),
            cursor.as_ref().map(|c| c.1),
            cursor.as_ref().map(|c| &c.2),
            cursor.as_ref().map(|c| c.3),
            limit + 1
        ])
        .map_err(|_| INACCESSIBLE)?;
    let mut entries = Vec::new();
    let mut next = Value::Null;
    let mut seen = 0;
    while seen < limit {
        let Some(row) = rows.next().map_err(|_| INACCESSIBLE)? else {
            break;
        };
        let workspace: String = row.get(0).map_err(|_| INACCESSIBLE)?;
        let session: String = row.get(1).map_err(|_| INACCESSIBLE)?;
        let timestamp: String = row.get(2).map_err(|_| INACCESSIBLE)?;
        let stamp: i64 = row.get(3).map_err(|_| INACCESSIBLE)?;
        let index: i64 = row.get(4).map_err(|_| INACCESSIBLE)?;
        let raw: Option<String> = row.get(5).map_err(|_| INACCESSIBLE)?;
        seen += 1;
        next = json!({"eventTimestamp":timestamp,"taskUpdatedAtMs":stamp,"taskId":id,"eventIndex":index});
        let raw = raw.as_deref().ok_or(UNSUPPORTED)?;
        if let Some(mut event) = object(raw) {
            if expected_workspace.is_some_and(|scope| {
                // The released canonical tracker event omits workspace; the
                // index then inherits it from the already matched parent task.
                // A supplied member must still match, never fall back.
                workspace != scope || session != id
                    || event.get("workspace").is_some_and(|value| value != scope)
                    || !canonical_event(&event, id)
                    || event.get("work_id").is_some_and(|v| v != id)
            }) {
                return Err(UNSUPPORTED);
            }
            let order = if preserve_order && canonical_event(&event, id) {
                EventOrder::from_row(raw, &event)
            } else {
                EventOrder::default()
            };
            if let Some(view) = interruption {
                entries.push((view.indexed(&event)?,order));
                continue;
            }
            if let Some(view) = observation {
                entries.push((view.indexed(index, &event)?, order));
                continue;
            }
            let scoped_overlay = scoped_observation && event.get("workspace").is_some();
            for (k, fallback) in [
                ("workspace", workspace.as_str()),
                ("taskId", id),
                ("sessionId", if session.is_empty() { id } else { &session }),
            ] {
                if text(&event[k]).is_empty() {
                    event[k] = json!(fallback);
                }
            }
            let projected = if scoped_overlay {
                retained_activity_display::clean_scoped_observation(event)?
            } else {
                retained_activity_display::clean(event)?
            };
            entries.push((projected, order));
        } else if expected_workspace.is_some() {
            return Err(UNSUPPORTED);
        }
    }
    let more = rows.next().map_err(|_| INACCESSIBLE)?.is_some();
    Ok((
        entries,
        json!({"totalCount":count,"hasMore":more,"nextCursor":next}),
    ))
}

fn object(raw: &str) -> Option<Value> {
    let v = serde_json::from_str::<Value>(raw).ok()?;
    v.is_object().then_some(v)
}
fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_owned()
}
fn first(v: &Value, keys: &[&str]) -> String {
    keys.iter()
        .map(|k| text(&v[*k]))
        .find(|v| !v.is_empty())
        .unwrap_or_default()
}
fn sanitize(text: &str, max: usize) -> String {
    let redacted: String = redact_display_text(text)
        .chars()
        .map(|c| if c.is_ascii_control() { ' ' } else { c })
        .collect();
    let text = redacted.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.encode_utf16().count() <= max {
        return text;
    }
    let mut position = 0;
    let prefix: String = text
        .chars()
        .take_while(|c| {
            position += c.len_utf16();
            position < max
        })
        .collect();
    format!("{}…", prefix.trim_end())
}
fn status(record: &Value) -> String {
    let raw = first(record, &["status", "state"])
        .trim()
        .to_ascii_lowercase()
        .replace([' ', '-'], "_");
    let cancellation_recorded = record["cancellationInitiator"]
        .as_str()
        .is_some_and(|initiator| !initiator.trim().is_empty());
    // A legacy inactivity marker only controls a row without durable
    // completion or cancellation evidence, as in the released status reader.
    if record["endReason"] == "inactivity_window"
        && record["completionKnown"] != true
        && !cancellation_recorded
    {
        return "inactive".into();
    }
    match raw.as_str() {
        "completed_with_warnings" => "completed".into(),
        "working" | "active" => "running".into(),
        "waiting" | "settling" | "open" => "planning".into(),
        "approval" | "awaiting_approval" => "waiting_for_approval".into(),
        "inactive" if record["completionKnown"] == true => "completed".into(),
        "inactive" if cancellation_recorded => "cancelled".into(),
        "inactive" if record["terminal"] == true || record["endReason"] == "terminal_failure" => {
            "failed".into()
        }
        "attention" if record["completionKnown"] == true => "completed".into(),
        "attention" => "failed".into(),
        "expired" if record["completionKnown"] == true => "completed".into(),
        "expired" => "inactive".into(),
        "" => "planning".into(),
        _ => raw,
    }
}
fn terminal(status: &str) -> bool {
    matches!(status, "completed" | "failed" | "cancelled")
}
fn supported_status(status: &str) -> bool {
    terminal(status) || status == "inactive"
}

fn normalized_record(raw: &str, id: &str) -> Option<Value> {
    // The separately admitted Goal projector requires an evidence-empty record.
    checked_record(raw, id, true).ok().flatten()
}

fn checked_record(raw: &str, id: &str, with_embedded_activity: bool) -> Result<Option<Value>> {
    let Some(mut v) = object(raw) else {
        return Ok(None);
    };
    if number(&v["version"]) != Some(3.0)
        || v["id"] != id
        || v["taskId"] != id
        || v["sessionId"] != id
    {
        return Ok(None);
    }
    v["status"] = json!(status(&v));
    for (key, max) in [
        ("title", 100),
        ("objective", 500),
        ("contextSummary", 3000),
        ("summary", 2000),
        ("resultSummary", 2000),
        ("currentStage", 500),
        ("currentActivity", 500),
        ("errorSummary", 500),
        ("terminalReason", 500),
        ("cancellationInitiator", 80),
        ("endReason", 120),
        ("resumeStatus", 80),
    ] {
        if let Some(s) = v[key].as_str() {
            v[key] = json!(sanitize(s, max));
        }
    }
    if v["status"] == "completed" {
        let label = first(&v["progress"], &["label"]);
        v["progress"] = json!({"mode":"complete","percentage":100,"label":if label.is_empty(){"Complete"}else{&label}});
        if text(&v["resultSummary"]).is_empty() && !text(&v["summary"]).is_empty() {
            v["resultSummary"] = v["summary"].clone();
        }
    } else if v["progress"].as_object().is_none() {
        v["progress"] = json!({"mode":"indeterminate"});
    }
    // The released summary and selected activity-only branches do not
    // expose embedded task events. An unsupported embedded shape must
    // not withhold these independent projections or be serialized in them.
    if !with_embedded_activity {
        v["events"] = json!([]);
        return Ok(Some(v));
    }
    let events = v["events"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e.is_object())
        .cloned()
        .map(retained_activity_display::clean)
        .collect::<Result<Vec<_>>>()?;
    v["events"] = json!(events);
    Ok(Some(v))
}

fn public_session(mut v: Value) -> Value {
    let stage = text(&v["currentStage"]);
    let activity = first(&v, &["currentActivity", "operation"]);
    if text(&v["title"]).is_empty() {
        let op = text(&v["operation"]).trim().to_owned();
        let space = text(&v["workspace"]).trim().to_owned();
        v["title"] = json!(if !op.is_empty()
            && !matches!(
                op.to_ascii_lowercase().as_str(),
                "task" | "request" | "tool call" | "mcp operation"
            ) {
            op
        } else if space.is_empty() {
            "Historical Rel.AI task".into()
        } else {
            format!("Historical task in {space}")
        });
    }
    v["toolCallCount"] = json!(
        number(&v["toolCallCount"])
            .or_else(|| number(&v["calls"]))
            .unwrap_or(0.0)
    );
    v["successfulToolCallCount"] =
        json!(number(&v["successfulToolCallCount"]).unwrap_or_else(|| {
            (number(&v["calls"]).unwrap_or(0.0) - number(&v["failures"]).unwrap_or(0.0)).max(0.0)
        }));
    v["failedToolCallCount"] = json!(
        number(&v["failedToolCallCount"])
            .or_else(|| number(&v["failures"]))
            .unwrap_or(0.0)
    );
    v["activeCalls"] = json!(0);
    v["currentOperations"] = json!([]);
    v["currentStage"] = json!(stage);
    v["currentActivity"] = json!(activity);
    let o = v.as_object_mut().expect("record");
    retained_plan::bound_display(o);
    for key in [
        "principalFingerprint",
        "version",
        "executionMode",
        "executionModeExplicit",
        "workflow",
        "workflowEvidence",
        "eventCounterReceipts",
    ] {
        o.remove(key);
    }
    for e in ["backgroundOperation", "backgroundOperations"] {
        if let Some(item) = o.get_mut(e) {
            fn trim(item: &mut Value) {
                if let Some(o) = item.as_object_mut() {
                    o.remove("signature");
                    o.remove("noticeScope");
                }
            }
            if let Some(items) = item.as_array_mut() {
                items.iter_mut().for_each(trim);
            } else {
                trim(item);
            }
        }
    }
    v
}

static GENERIC: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
    r"(?i)^(?:planning(?: next step)?|waiting for the next task step|ready for the next step|reviewing result|running tool|inspect(?:ing)? repository|read repository content|searched repository content|ran a repository command)\.?$").unwrap()
});
static COMMAND: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
    r"(?i)^(?:ran\s+)?(?:powershell(?:\.exe)?|pwsh(?:\.exe)?|cmd(?:\.exe)?|bash|sh|zsh|node(?:\.exe)?|python(?:\.exe)?)(?:\s|$)").unwrap()
});
static SUPPORT: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
    r"(?i)^(?:(?:\.relai|\.cache|\.tmp|tmp|temp|artifacts?/tools?|vendor/tools?)(?:/|$)|(?:tools?|tooling)/.*\.(?:jar|exe|msi|zip|7z|tgz|tar\.gz|whl|appimage)$)").unwrap()
});

fn summary(mut v: Value, stamp: i64, count: i64) -> Result<Value> {
    let status = text(&v["status"]);
    if !supported_status(&status) {
        return Err(UNSUPPORTED);
    }
    let terminal = terminal(&status);
    let completion = status == "completed" || v["completionKnown"] == true;
    v["historyUpdatedAtMs"] = json!(stamp);
    v["recordedEventCount"] = json!(count);
    v["completionKnown"] = json!(completion);
    v["state"] = json!(if terminal { "ended" } else { "inactive" });
    for (field, fallback) in [
        ("calls", "toolCallCount"),
        ("toolCallCount", "calls"),
        ("failedToolCallCount", "failures"),
        ("failures", "failedToolCallCount"),
        ("successfulToolCallCount", "successfulToolCallCount"),
    ] {
        v[field] = json!(
            number(&v[field])
                .or_else(|| number(&v[fallback]))
                .unwrap_or(0.0)
                .max(0.0)
        );
    }
    let initial = v["changedFiles"]
        .as_array()
        .into_iter()
        .flatten()
        .map(text)
        .filter(|s| !s.is_empty());
    let mut seen = HashSet::new();
    let files = initial
        .filter(|s| seen.insert(s.clone()))
        .collect::<Vec<_>>();
    let mut unique = HashSet::new();
    let (artifact, product): (Vec<_>, Vec<_>) = files
        .iter()
        .map(|s| {
            let n = s.trim().replace('\\', "/");
            n.strip_prefix("./").unwrap_or(&n).to_owned()
        })
        .filter(|n| !n.is_empty() && unique.insert(n.clone()))
        .partition(|n| SUPPORT.is_match(n));
    let file_count = number(&v["changedFileCount"])
        .unwrap_or(0.0)
        .max(files.len() as f64);
    let product_count = number(&v["productChangedFileCount"])
        .unwrap_or(0.0)
        .max(product.len() as f64);
    let support_count = number(&v["supportArtifactCount"])
        .unwrap_or(0.0)
        .max(artifact.len() as f64);
    v["changedFiles"] = json!(files.iter().take(200).collect::<Vec<_>>());
    v["changedFileCount"] = json!(file_count);
    v["changedFilesTruncated"] =
        json!(v["changedFilesTruncated"] == true || file_count > files.len().min(200) as f64);
    v["productChangedFileCount"] = json!(product_count);
    v["supportArtifactCount"] = json!(support_count);
    for (field, include, alternates) in [
        (
            "endedAt",
            terminal,
            vec!["endedAt", "completedAt", "cancelledAt", "updatedAt"],
        ),
        (
            "completedAt",
            status == "completed",
            vec!["completedAt", "endedAt", "updatedAt"],
        ),
        (
            "cancelledAt",
            status == "cancelled",
            vec!["cancelledAt", "endedAt", "updatedAt"],
        ),
    ] {
        let timestamp = first(&v, &alternates);
        v[field] = if include && !timestamp.is_empty() {
            json!(timestamp)
        } else {
            Value::Null
        };
    }
    v = public_session(v);
    v.as_object_mut().expect("record").remove("events");
    let display = ["currentActivity", "currentStage", "objective", "title"]
        .into_iter()
        .map(|k| sanitize(&text(&v[k]), 240))
        .find(|s| !s.is_empty() && !GENERIC.is_match(s) && !COMMAND.is_match(s))
        .unwrap_or_else(|| {
            if terminal {
                "Task ended.".into()
            } else {
                "Task is open.".into()
            }
        });
    let stage = match status.as_str() {
        "completed" => "Completed",
        "failed" => "Needs attention",
        _ if terminal => "Task ended",
        _ => "Working on task",
    };
    v["semanticProgress"] = json!({"currentStage":stage,"currentActivity":display,"milestones":[],
        "productFiles":product,"supportArtifacts":artifact,
        "productChangedFileCount":product_count,"supportArtifactCount":support_count});
    Ok(v)
}
