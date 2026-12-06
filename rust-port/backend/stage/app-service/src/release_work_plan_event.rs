//! Prospective activity only for this still-selected app-owned ordinary Work recorder.
//! Neither imported audit/event bodies nor forged old acknowledgements qualify.
use super::{Fault, Result, Retained, Scope, operation_page, read_tx, retained, work_close};
use rusqlite::{Connection, TransactionBehavior, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const MAX_EVENTS: usize = 200;
const MAX_EVENT_BYTES: i64 = 4096;

#[derive(Clone, Copy)]
pub(crate) struct PlanEventFence {
    count: usize,
    digest: [u8; 32],
    saturated: bool,
    has_plan: bool,
}

impl PlanEventFence {
    pub(crate) fn empty() -> Self {
        Self {
            count: 0,
            digest: Sha256::digest(b"[]").into(),
            saturated: false,
            has_plan: false,
        }
    }

    pub(crate) fn has_visible_events(&self) -> bool {
        self.count > 0 && !self.saturated
    }

    pub(super) fn can_record_terminal(&self) -> bool {
        self.has_plan && self.count < MAX_EVENTS && !self.saturated
    }

    fn for_array(events: &[Value], saturated: bool) -> Result<Self> {
        let serialized = serde_json::to_vec(events).map_err(|_| Fault::Persistence)?;
        Ok(Self {
            count: events.len(),
            digest: Sha256::digest(serialized).into(),
            saturated,
            has_plan: events.iter().any(|item| item["action"] == "work.plan"),
        })
    }

    fn matches(&self, events: &[Value]) -> Result<bool> {
        let present = Self::for_array(events, self.saturated)?;
        Ok(present.count == self.count && present.digest == self.digest && present.has_plan == self.has_plan)
    }
}

pub(crate) struct OwnedWorkInvocation {
    operation: String,
    started_ms: i64,
    started: Instant,
}

impl OwnedWorkInvocation {
    pub(crate) fn start(operation: String) -> Result<Self> {
        if !is_invocation_id(&operation) {
            return Err(Fault::Persistence);
        }
        let started = Instant::now();
        let started_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|d| i64::try_from(d.as_millis()).ok())
            .filter(|ms| *ms > 0)
            .ok_or(Fault::Persistence)?;
        Ok(Self {
            operation,
            started_ms,
            started,
        })
    }
}

fn is_invocation_id(id: &str) -> bool {
    let b = id.as_bytes();
    b.len() == 36
        && b[14] == b'4'
        && matches!(b[19], b'8' | b'9' | b'a' | b'b')
        && b.iter().enumerate().all(|(i, v)| match i {
            8 | 13 | 18 | 23 => *v == b'-',
            _ => matches!(v, b'0'..=b'9' | b'a'..=b'f'),
        })
}

fn exact_ordinary_source(tx: &Connection, scope: &Scope, row: &Retained) -> Result<()> {
    work_close::exact_normal(tx, scope, &row.value)?;
    let goal_link = format!("chatgpt_goal_link:{}", scope.work);
    let linked: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM state_meta WHERE key=?)",
            [goal_link],
            |r| r.get(0),
        )
        .map_err(|_| Fault::Persistence)?;
    let has_integrity: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM main.task_integrity_tasks WHERE task_id=?1)",
            [&scope.work],
            |r| r.get(0),
        )
        .map_err(|_| Fault::Persistence)?;
    if linked
        || has_integrity
        || !row.summary_archive_absent
        || !operation_page::archive_absent(&row.value)
    {
        return Err(Fault::Unsupported);
    }
    Ok(())
}

pub(super) fn eligible(tx: &Connection, scope: &Scope, row: &Retained) -> Result<()> {
    exact_ordinary_source(tx, scope, row)?;
    if row.value["status"] != "planning"
        || row.value["state"] != "waiting"
        || row.value["completionKnown"] != false
        || row.value["validation"] != "not_run"
        || !row.value["endedAt"].is_null()
    {
        return Err(Fault::Unsupported);
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum PlanningEvent {
    Plan,
    Context,
}

impl PlanningEvent {
    fn fields(self) -> (&'static str, &'static str) {
        match self {
            Self::Plan => ("work.plan", "Task plan updated"),
            Self::Context => ("work.context", "Read task context"),
        }
    }
}

fn event_wire(
    kind: PlanningEvent,
    scope: &Scope,
    operation: &str,
    sequence: usize,
    start: &str,
    completion: &str,
    duration: u64,
) -> Value {
    let (action, title) = kind.fields();
    let mut event = json!({
        "schemaVersion":3,"eventId":operation,"operationId":operation,
        "taskId":scope.work,"sessionId":scope.work,"sequence":sequence,
        "timestamp":completion,"category":"tool","action":action,"status":"succeeded","ok":true,
        "title":title,"summary":"Completed successfully",
        "startedAt":start,"completedAt":completion,"durationMs":duration,
        "tool":{"name":"relai_work","operation":title,"invocationId":operation},
        "metadata":{"internalOperation":action}
    });
    if matches!(kind, PlanningEvent::Context) {
        event["result"] = json!({"outcome":"Completed successfully","warningCount":0});
        event["metadata"]["publicAction"] = json!("context");
    }
    event
}

fn canonical_event(scope: &Scope, sequence: usize, e: &Value) -> Option<()> {
    let operation = e["eventId"].as_str().filter(|v| is_invocation_id(v))?;
    let start = e["startedAt"].as_str()?;
    let complete = e["completedAt"].as_str()?;
    let duration = e["durationMs"].as_u64()?;
    let kind = match e["action"].as_str()? {
        "work.plan" => PlanningEvent::Plan,
        "work.context" => PlanningEvent::Context,
        _ => return None,
    };
    if !work_close::plausible_iso(start)
        || !work_close::plausible_iso(complete)
        || start > complete
        || *e != event_wire(kind, scope, operation, sequence, start, complete, duration)
    {
        return None;
    }
    Some(())
}

pub(crate) struct OwnedPlanEventEntry {
    pub(crate) event_index: i64,
    pub(crate) event_timestamp: String,
    pub(crate) wire: Value,
}

pub(crate) struct OwnedPlanEventSnapshot {
    pub(crate) task_updated_at_ms: i64,
    pub(crate) entries: Vec<OwnedPlanEventEntry>,
    pub(crate) session: Value,
}

fn checked_index(
    tx: &Connection,
    scope: &Scope,
    stored: &Retained,
    fence: &PlanEventFence,
    terminal: Option<TerminalEventAction>,
) -> Result<Vec<OwnedPlanEventEntry>> {
    let events = stored.value["events"]
        .as_array()
        .filter(|a| a.len() <= MAX_EVENTS)
        .ok_or(Fault::WorkUnavailable)?;
    if !fence.matches(events)? {
        return Err(Fault::WorkUnavailable);
    }
    let mut sql = tx
        .prepare(
            "SELECT event_key,event_index,event_timestamp,task_updated_at_ms,workspace,session_id,
             CASE WHEN LENGTH(CAST(payload AS BLOB)) <= ?2 THEN payload END
         FROM main.task_history_events WHERE task_id=?1 ORDER BY event_index ASC LIMIT ?3",
        )
        .map_err(|_| Fault::Persistence)?;
    let mut rows = sql
        .query(params![scope.work, MAX_EVENT_BYTES, MAX_EVENTS as i64 + 1])
        .map_err(|_| Fault::Persistence)?;
    let mut view = Vec::with_capacity(events.len());
    for (i, e) in events.iter().enumerate() {
        if let Some(action) = terminal.filter(|_| i + 1 == events.len()) {
            canonical_terminal_event(scope, action, &stored.value, i + 1, e)?;
        } else {
            canonical_event(scope, i + 1, e).ok_or(Fault::WorkUnavailable)?;
        }
        let row = rows
            .next()
            .map_err(|_| Fault::Persistence)?
            .ok_or(Fault::WorkUnavailable)?;
        let key: String = row.get(0).map_err(|_| Fault::Persistence)?;
        let idx: i64 = row.get(1).map_err(|_| Fault::Persistence)?;
        let timestamp: String = row.get(2).map_err(|_| Fault::Persistence)?;
        let task_ms: i64 = row.get(3).map_err(|_| Fault::Persistence)?;
        let workspace: String = row.get(4).map_err(|_| Fault::Persistence)?;
        let session: String = row.get(5).map_err(|_| Fault::Persistence)?;
        let raw: Option<String> = row.get(6).map_err(|_| Fault::Persistence)?;
        let indexed: Value = serde_json::from_str(raw.as_deref().ok_or(Fault::WorkUnavailable)?)
            .map_err(|_| Fault::WorkUnavailable)?;
        if *e != indexed
            || key
                != format!(
                    "id:{}",
                    e["eventId"].as_str().ok_or(Fault::WorkUnavailable)?
                )
            || e["timestamp"] != timestamp
            || task_ms != stored.updated
            || idx != i as i64
            || !workspace.is_empty()
            || session != scope.work
        {
            return Err(Fault::WorkUnavailable);
        }
        let mut wire = e.clone(); // already completely matched against typed static fields.
        wire["workspace"] = json!("");
        view.push(OwnedPlanEventEntry {
            event_index: idx,
            event_timestamp: timestamp,
            wire,
        });
    }
    if rows.next().map_err(|_| Fault::Persistence)?.is_some() {
        return Err(Fault::WorkUnavailable);
    }
    Ok(view)
}

/// Called only after the actual conditional Plan mutation and its maintained
/// row have succeeded in the same *still uncommitted* immediate transaction.
pub(super) fn record_after_plan_cas(
    tx: &Connection,
    scope: &Scope,
    committed: Retained,
    fence: &PlanEventFence,
    op: OwnedWorkInvocation,
) -> Result<PlanEventFence> {
    record_planning(tx, scope, committed, fence, op, PlanningEvent::Plan)
}

/// A Context response can only accompany its actual committed operation.
/// Unlike Plan saturation, this operation has no separate successful effect
/// when no event can be written. Refuse without touching the row at capacity.
pub(super) fn record_context(
    tx: &Connection,
    scope: &Scope,
    row: Retained,
    fence: &PlanEventFence,
    op: OwnedWorkInvocation,
) -> Result<PlanEventFence> {
    if fence.saturated || fence.count >= MAX_EVENTS {
        return Err(Fault::InvalidTaskState);
    }
    record_planning(tx, scope, row, fence, op, PlanningEvent::Context)
}

fn record_planning(
    tx: &Connection,
    scope: &Scope,
    mut committed: Retained,
    fence: &PlanEventFence,
    op: OwnedWorkInvocation,
    kind: PlanningEvent,
) -> Result<PlanEventFence> {
    eligible(tx, scope, &committed)?;
    let view = checked_index(tx, scope, &committed, fence, None)?;
    if fence.count == MAX_EVENTS {
        // Do not invent an eviction/backfill policy or block normal Plan
        // control. A further recorded plan change disables this finite view.
        return Ok(PlanEventFence {
            saturated: true,
            ..*fence
        });
    }
    let (now, iso, started): (i64, String, String) = tx.query_row(
        "SELECT CAST(unixepoch('subsec')*1000 AS INTEGER), strftime('%Y-%m-%dT%H:%M:%fZ','now'),
                strftime('%Y-%m-%dT%H:%M:%fZ', (?1 / 1000.0), 'unixepoch')",
        [op.started_ms], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))
    ).map_err(|_| Fault::Persistence)?;
    let duration =
        u64::try_from(op.started.elapsed().as_millis()).map_err(|_| Fault::Persistence)?;
    if now < op.started_ms
        || !work_close::plausible_iso(&iso)
        || view.last().is_some_and(|last| last.event_timestamp > iso)
    {
        return Err(Fault::Persistence);
    }
    let updated = if matches!(kind, PlanningEvent::Context) {
        if now < committed.updated {
            return Err(Fault::Persistence);
        }
        committed.value["updatedAt"] = json!(&iso);
        committed.value["lastActivityAt"] = json!(&iso);
        committed.value["lastOperation"] = json!(kind.fields().1);
        now
    } else {
        committed.updated
    };
    let events = committed.value["events"]
        .as_array_mut()
        .ok_or(Fault::WorkUnavailable)?;
    let next = event_wire(
        kind,
        scope,
        &op.operation,
        events.len() + 1,
        &started,
        &iso,
        duration,
    );
    canonical_event(scope, events.len() + 1, &next).ok_or(Fault::Persistence)?;
    events.push(next);
    let final_fence = PlanEventFence::for_array(events, false)?;
    let expected = serde_json::to_string(&committed.value).map_err(|_| Fault::Persistence)?;
    if expected.len() as i64 > super::MAX_ROW {
        return Err(Fault::Persistence);
    }
    // Preserve the original payload-only Plan CAS and its trigger behavior.
    // Context additionally advances only this task's recorded activity clock.
    let changed = if matches!(kind, PlanningEvent::Context) {
        tx.execute(
            "UPDATE task_history SET payload=?1,updated_at_ms=?2
                WHERE id=?3 AND payload=?4 AND updated_at_ms=?5",
            params![expected, updated, scope.work, committed.serialized, committed.updated],
        )
    } else {
        tx.execute(
            "UPDATE task_history SET payload=?1 WHERE id=?2 AND payload=?3 AND updated_at_ms=?4",
            params![expected, scope.work, committed.serialized, committed.updated],
        )
    };
    if changed.map_err(|_| Fault::Persistence)? != 1 {
        return Err(Fault::Persistence);
    }
    let stored = retained(tx, scope).map_err(|_| Fault::Persistence)?;
    if stored.updated != updated || stored.serialized != expected {
        return Err(Fault::Persistence);
    }
    checked_index(tx, scope, &stored, &final_fence, None).map_err(|_| Fault::Persistence)?;
    Ok(final_fence)
}

pub(crate) fn read_owned_plan_events(
    db: &mut Connection,
    scope: &Scope,
    fence: &PlanEventFence,
) -> Result<OwnedPlanEventSnapshot> {
    if !fence.has_visible_events() {
        return Err(Fault::Unsupported);
    }
    let tx = read_tx(db, TransactionBehavior::Deferred)?;
    let row = retained(&tx, scope)?;
    eligible(&tx, scope, &row)?;
    let session = super::dashboard_projection::full_session(&row.value, scope)?;
    let mut entries = checked_index(&tx, scope, &row, fence, None)?;
    sort_entries(&mut entries);
    tx.commit().map_err(|_| Fault::Persistence)?;
    Ok(OwnedPlanEventSnapshot {
        task_updated_at_ms: row.updated,
        entries,
        session,
    })
}

fn sort_entries(entries: &mut [OwnedPlanEventEntry]) {
    // One exact selected task and one summary stamp: timestamp then index.
    entries.sort_by(|a, b| {
        b.event_timestamp
            .cmp(&a.event_timestamp)
            .then(b.event_index.cmp(&a.event_index))
    });
}

#[derive(Clone, Copy)]
pub(super) enum TerminalEventAction {
    Finish,
    Complete,
    Cancel,
}

impl TerminalEventAction {
    fn action(self) -> &'static str {
        match self {
            Self::Finish => "finish",
            Self::Complete => "complete",
            Self::Cancel => "cancel",
        }
    }

    fn event_info(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Finish | Self::Complete => {
                ("work.finish", "task.completion.committed", "Task completed")
            }
            Self::Cancel => (
                "work.cancel",
                "task.cancellation.committed",
                "Cancel work session",
            ),
        }
    }

    fn safe_note(self, value: &Value) -> Result<String> {
        let field = match self {
            Self::Finish | Self::Complete
                if value["status"] == "completed"
                    && value["completionKnown"] == true
                    && value["endReason"] == "explicit_completion"
                    && value["validation"] == "not_required"
                    && value["summary"] == value["resultSummary"]
                    && value["completedAt"] == value["endedAt"]
                    && value["cancelledAt"].is_null()
                    && value["lastTool"] == "work.finish" =>
            {
                "resultSummary"
            }
            Self::Cancel
                if value["status"] == "cancelled"
                    && value["completionKnown"] == false
                    && value["endReason"] == "explicit_cancellation"
                    && value["validation"] == "not_run"
                    && value["cancelledAt"] == value["endedAt"]
                    && value["completedAt"].is_null()
                    && value["lastTool"] == "work.cancel" =>
            {
                "terminalReason"
            }
            _ => return Err(Fault::WorkUnavailable),
        };
        if value["state"] != "ended"
            || value["lastOutcome"] != "succeeded"
            || !value["endedAt"]
                .as_str()
                .is_some_and(work_close::plausible_iso)
        {
            return Err(Fault::WorkUnavailable);
        }
        let note = value[field]
            .as_str()
            .filter(|note| !note.is_empty())
            .ok_or(Fault::WorkUnavailable)?;
        // Same stronger local Dashboard rule, applied to the whole canonical
        // note before the presentation cap; not raw attachment arguments.
        Ok(super::dashboard_projection::display(note, 500))
    }
}

fn terminal_wire(
    scope: &Scope,
    action: TerminalEventAction,
    operation: &str,
    sequence: usize,
    started: &str,
    timestamp: &str,
    note: &str,
) -> Value {
    let (tool, event_type, title) = action.event_info();
    json!({
        "schemaVersion":3,"eventId":operation,"operationId":operation,
        "taskId":scope.work,"sessionId":scope.work,"sequence":sequence,
        "timestamp":timestamp,"startedAt":started,"eventType":event_type,
        "category":"tool","action":action.action(),"status":"succeeded","ok":true,
        "tool":tool,"title":title,"summary":note,"metadata":{"internalOperation":tool}
    })
}

fn canonical_terminal_event(
    scope: &Scope,
    action: TerminalEventAction,
    value: &Value,
    sequence: usize,
    event: &Value,
) -> Result<()> {
    let operation = event["eventId"]
        .as_str()
        .filter(|v| is_invocation_id(v))
        .ok_or(Fault::WorkUnavailable)?;
    let started = event["startedAt"]
        .as_str()
        .filter(|s| work_close::plausible_iso(s))
        .ok_or(Fault::WorkUnavailable)?;
    let timestamp = event["timestamp"]
        .as_str()
        .filter(|s| work_close::plausible_iso(s))
        .ok_or(Fault::WorkUnavailable)?;
    let ended = value["endedAt"]
        .as_str()
        .filter(|s| work_close::plausible_iso(s))
        .ok_or(Fault::WorkUnavailable)?;
    if started > ended
        || ended > timestamp
        || *event
            != terminal_wire(
                scope,
                action,
                operation,
                sequence,
                started,
                timestamp,
                &action.safe_note(value)?,
            )
    {
        return Err(Fault::WorkUnavailable);
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(crate) struct TerminalActivityFence {
    events: PlanEventFence,
    action: TerminalEventAction,
    stamp: i64,
    seal: [u8; 32],
}

fn terminal_seal(row: &Retained) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"relai-current-ordinary-terminal-activity-v1\0");
    hash.update(row.serialized.as_bytes());
    hash.update(b"\0");
    hash.update(row.summary_serialized.as_bytes());
    hash.finalize().into()
}

/// Only after the true nonduplicate close CAS verified the maintained terminal
/// row, and before the existing immediate transaction commits anything.
pub(super) fn record_after_close_cas(
    tx: &Connection,
    scope: &Scope,
    mut committed: Retained,
    prior: &PlanEventFence,
    action: TerminalEventAction,
    operation: OwnedWorkInvocation,
) -> Result<(Retained, TerminalActivityFence)> {
    exact_ordinary_source(tx, scope, &committed)?;
    if !committed.summary_terminal_matches || !prior.can_record_terminal() {
        return Err(Fault::WorkUnavailable);
    }
    let view = checked_index(tx, scope, &committed, prior, None)?;
    let note = action.safe_note(&committed.value)?;
    let (now, timestamp, started): (i64,String,String) = tx.query_row(
        "SELECT CAST(unixepoch('subsec')*1000 AS INTEGER), strftime('%Y-%m-%dT%H:%M:%fZ','now'),
          strftime('%Y-%m-%dT%H:%M:%fZ', (?1 / 1000.0), 'unixepoch')",
        [operation.started_ms], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))
    ).map_err(|_| Fault::Persistence)?;
    if now < operation.started_ms
        || view
            .last()
            .is_some_and(|last| last.event_timestamp > timestamp)
    {
        return Err(Fault::Persistence);
    }
    let sequence = prior.count + 1;
    let event = terminal_wire(
        scope,
        action,
        &operation.operation,
        sequence,
        &started,
        &timestamp,
        &note,
    );
    canonical_terminal_event(scope, action, &committed.value, sequence, &event)
        .map_err(|_| Fault::Persistence)?;
    let events = committed.value["events"]
        .as_array_mut()
        .ok_or(Fault::WorkUnavailable)?;
    events.push(event);
    let events_fence = PlanEventFence::for_array(events, false)?;
    let expected = serde_json::to_string(&committed.value).map_err(|_| Fault::Persistence)?;
    if expected.len() as i64 > super::MAX_ROW || tx.execute(
        "UPDATE task_history SET payload=?1 WHERE id=?2 AND payload=?3 AND updated_at_ms=?4",
        params![expected,scope.work,committed.serialized,committed.updated],
    ).map_err(|_| Fault::Persistence)? != 1 {
        return Err(Fault::Persistence);
    }
    let stored = retained(tx, scope).map_err(|_| Fault::Persistence)?;
    if stored.serialized != expected
        || stored.updated != committed.updated
        || !stored.summary_terminal_matches
    {
        return Err(Fault::Persistence);
    }
    checked_index(tx, scope, &stored, &events_fence, Some(action))
        .map_err(|_| Fault::Persistence)?;
    let seal = TerminalActivityFence {
        events: events_fence,
        action,
        stamp: stored.updated,
        seal: terminal_seal(&stored),
    };
    Ok((stored, seal))
}

pub(crate) fn read_owned_terminal_events(
    db: &mut Connection,
    scope: &Scope,
    fence: &TerminalActivityFence,
) -> Result<OwnedPlanEventSnapshot> {
    let tx = read_tx(db, TransactionBehavior::Deferred)?;
    let row = retained(&tx, scope)?;
    exact_ordinary_source(&tx, scope, &row)?;
    if !fence.events.has_visible_events()
        || !row.summary_terminal_matches
        || row.updated != fence.stamp
        || terminal_seal(&row) != fence.seal
    {
        return Err(Fault::WorkUnavailable);
    }
    let session = super::dashboard_projection::full_session(&row.value, scope)?;
    let mut entries = checked_index(&tx, scope, &row, &fence.events, Some(fence.action))?;
    sort_entries(&mut entries);
    tx.commit().map_err(|_| Fault::Persistence)?;
    Ok(OwnedPlanEventSnapshot {
        task_updated_at_ms: row.updated,
        entries,
        session,
    })
}
