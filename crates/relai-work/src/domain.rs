//! 1.3.0 projectless manual Work actions on a service-owned offline state copy.
//! The caller must supply that SQLite connection and an authorized retained
//! Work scope. This module opens no paths and grants no identity, command,
//! account, activation, scheduling, process or browser authority.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
mod work_begin;
pub use work_begin::begin;
pub(crate) use work_begin::{OwnedBeginLabels, begin_owned, begin_owned_next, recover_owned_begin};
mod work_close;
pub use work_close::close;
#[cfg(target_os = "linux")]
pub(crate) use work_close::close_owned;
mod operation_page;
pub(crate) use operation_page::WorkChannel;
mod plan_feedback;
pub(crate) use plan_feedback::{ConfirmedClose, PlanFeedback};
#[cfg(target_os = "linux")]
mod plan_event;
#[cfg(target_os = "linux")]
pub(crate) use plan_event::{
    OwnedPlanEventSnapshot, OwnedWorkInvocation, PlanEventFence, TerminalActivityFence,
    read_owned_plan_events, read_owned_terminal_events,
};
#[cfg(target_os = "linux")]
mod context;
#[cfg(target_os = "linux")]
pub(crate) use context::context_owned;
mod status_budget;
/// Apply the existing byte receipt to a successful MCP status result.
#[cfg(target_os = "linux")]
pub fn add_wire_status_budget(args: &Value, result: &mut Value) {
    if args["action"] == "status"
        && result["isError"] == false
        && let Ok(Some(max_bytes)) = status_budget::status_budget_field(args)
    {
        status_budget::returned_status_budget(result, max_bytes);
    }
}
#[cfg(target_os = "linux")]
pub(crate) mod dashboard_projection;

const MAX_ROW: i64 = 1_048_576;
const MAX_REVISION: u64 = 9_007_199_254_740_991;
const STATUSES: &[&str] = &["pending", "in_progress", "completed", "blocked", "skipped"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    InvalidInput,
    InvalidOperationCursor,
    WorkUnavailable,
    GoalUnavailable,
    InvalidTaskState,
    Unsupported,
    Persistence,
}
impl Fault {
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidInput => "INVALID_TASK_INPUT",
            Self::InvalidOperationCursor => "INVALID_OPERATION_CURSOR",
            Self::WorkUnavailable => "TASK_NOT_FOUND",
            Self::GoalUnavailable => "GOAL_NOT_FOUND",
            Self::InvalidTaskState => "INVALID_TASK_STATE",
            Self::Unsupported => "UNSUPPORTED_WORK_ACTION",
            Self::Persistence => "TASK_PLAN_PERSISTENCE_FAILED",
        }
    }
}
type Result<T> = std::result::Result<T, Fault>;

pub struct Scope {
    owner: String,
    work: String,
}
impl Scope {
    /// Scope assertions must come from the trusted local router, not request
    /// arguments. This is a projectless-only local state contract.
    pub fn projectless(owner_fingerprint: &str, work_id: &str) -> Result<Self> {
        if owner_fingerprint.len() != 43
            || !URL_SAFE_NO_PAD
                .decode(owner_fingerprint)
                .is_ok_and(|b| b.len() == 32)
            || !(1..=200).contains(&work_id.len())
            || !work_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':'))
        {
            return Err(Fault::InvalidInput);
        }
        Ok(Self {
            owner: owner_fingerprint.into(),
            work: work_id.into(),
        })
    }
}

fn schema(tx: &Connection) -> Result<()> {
    for (key, want) in [("schema_version", "2"), ("extension_schema_version", "6")] {
        let val: String = tx
            .query_row("SELECT value FROM state_meta WHERE key=?", [key], |r| {
                r.get(0)
            })
            .map_err(|_| Fault::Persistence)?;
        if val != want {
            return Err(Fault::Persistence);
        }
    }
    Ok(())
}

fn exact_row(value: &Value, scope: &Scope) -> bool {
    value["version"] == 3
        && ["id", "taskId", "sessionId"]
            .iter()
            .all(|k| value[k] == scope.work)
        && value["principalFingerprint"] == scope.owner
        && value["workspace"] == ""
}

struct Retained {
    value: Value,
    summary_context: Option<Value>,
    summary_archive_absent: bool,
    summary_terminal_matches: bool,
    serialized: String,
    summary_serialized: String,
    updated: i64,
}

fn retained(tx: &Connection, scope: &Scope) -> Result<Retained> {
    // Read IDs captured by the trusted local router, never override ownership
    // from call arguments. Both source and maintained summary must agree.
    let result = tx
        .query_row(
            "SELECT h.updated_at_ms, h.payload, s.payload, s.status FROM task_history h
             JOIN task_history_summaries s ON s.id=h.id
             WHERE h.id=?1 AND s.workspace='' AND s.updated_at_ms=h.updated_at_ms
             AND length(CAST(h.payload AS BLOB)) BETWEEN 1 AND ?3
             AND length(CAST(s.payload AS BLOB)) BETWEEN 1 AND ?3
             AND CASE WHEN json_valid(h.payload)
                 THEN json_extract(h.payload,'$.principalFingerprint')=?2 END
             AND CASE WHEN json_valid(s.payload)
                 THEN json_extract(s.payload,'$.principalFingerprint')=?2 END",
            params![scope.work, scope.owner, MAX_ROW],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )
        .optional()
        .map_err(|_| Fault::Persistence)?
        .ok_or(Fault::WorkUnavailable)?;
    let (updated, serialized, raw_summary, status) = result;
    let value: Value = serde_json::from_str(&serialized).map_err(|_| Fault::WorkUnavailable)?;
    let summary: Value = serde_json::from_str(&raw_summary).map_err(|_| Fault::WorkUnavailable)?;
    if updated < 1
        || !exact_row(&value, scope)
        || !exact_row(&summary, scope)
        || value["status"] != status
        || summary["status"] != status
        || !matches!(
            status.as_str(),
            "queued"
                | "planning"
                | "running"
                | "waiting_for_approval"
                | "blocked"
                | "validating"
                | "validation_failed"
                | "inactive"
                | "completed"
                | "failed"
                | "cancelling"
                | "cancelled"
        )
        || value["plan"] != summary["plan"]
        || value["plan"]["revision"]
            .as_u64()
            .is_none_or(|v| !(1..=MAX_REVISION).contains(&v))
        || normalize_steps(&value["plan"]["steps"]).is_err()
    {
        return Err(Fault::WorkUnavailable);
    }
    Ok(Retained {
        summary_terminal_matches: plan_feedback::maintained_terminal_matches(&value, &summary),
        value,
        summary_context: summary.get("contextSummary").cloned(),
        summary_archive_absent: operation_page::archive_absent(&summary),
        serialized,
        summary_serialized: raw_summary,
        updated,
    })
}

fn safe_text(raw: &str, limit: usize) -> String {
    let clean = crate::redact_display_text(raw)
        .split(|c: char| c.is_ascii_control() || c.is_whitespace() || c == '\u{feff}')
        .filter(|v| !v.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if clean.encode_utf16().count() <= limit {
        return clean;
    }
    let mut n = 0;
    let prefix: String = clean
        .chars()
        .take_while(|c| {
            n += c.len_utf16();
            n < limit
        })
        .collect();
    format!("{}…", prefix.trim_end())
}

// Explicit caller-authored, optional local display text. This is not a
// conversation key, a transcript, or a recovery/repository lookup hint.
const HOST_CAPSULE_MAX_UTF16: usize = 3000;

fn host_capsule(value: &Value) -> Result<Option<String>> {
    let input = value
        .as_str()
        .filter(|v| v.encode_utf16().count() <= HOST_CAPSULE_MAX_UTF16)
        .ok_or(Fault::InvalidInput)?;
    let bounded = safe_text(input, HOST_CAPSULE_MAX_UTF16);
    Ok((!bounded.is_empty()).then_some(bounded))
}

fn normalize_steps(input: &Value) -> Result<Vec<Value>> {
    let input = input
        .as_array()
        .filter(|a| (1..=50).contains(&a.len()))
        .ok_or(Fault::InvalidInput)?;
    let mut result = Vec::with_capacity(input.len());
    for (i, raw) in input.iter().enumerate() {
        let obj = raw.as_object().ok_or(Fault::InvalidInput)?;
        if obj
            .keys()
            .any(|k| !matches!(k.as_str(), "id" | "title" | "status" | "detail"))
        {
            return Err(Fault::InvalidInput);
        }
        let status = raw["status"]
            .as_str()
            .filter(|s| STATUSES.contains(s))
            .ok_or(Fault::InvalidInput)?;
        let text = |key: &str, cap| -> Result<Option<String>> {
            obj.get(key)
                .map(|v| {
                    let s = v
                        .as_str()
                        .filter(|s| s.encode_utf16().count() <= cap)
                        .ok_or(Fault::InvalidInput)?;
                    Ok(safe_text(s, cap))
                })
                .transpose()
        };
        let title = text("title", 300)?
            .filter(|s| !s.is_empty())
            .ok_or(Fault::InvalidInput)?;
        let id = text("id", 80)?
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("step-{}", i + 1));
        let mut step = json!({"id":id,"title":title,"status":status});
        if let Some(detail) = text("detail", 500)?.filter(|s| !s.is_empty()) {
            step["detail"] = json!(detail);
        }
        result.push(step);
    }
    Ok(result)
}

/// The public flat checklist update accepted by Work and task-scoped Read.
/// Fields are validated and normalized by the existing Work plan owner.
pub struct InlineWorkProgress {
    id: String,
    status: String,
    detail: Option<String>,
}

impl InlineWorkProgress {
    pub fn parse(value: &Value) -> Result<Self> {
        let fields = value.as_object().ok_or(Fault::InvalidInput)?;
        if fields.keys().any(|k| !matches!(k.as_str(), "id" | "status" | "detail")) {
            return Err(Fault::InvalidInput);
        }
        let id = fields.get("id").and_then(Value::as_str).filter(|s| {
            (1..=80).contains(&s.encode_utf16().count())
        }).ok_or(Fault::InvalidInput)?;
        let status = fields.get("status").and_then(Value::as_str).filter(|s| {
            STATUSES.contains(s)
        }).ok_or(Fault::InvalidInput)?;
        let detail = fields.get("detail").map(|v| {
            let raw = v.as_str().filter(|s| s.encode_utf16().count() <= 500)
                .ok_or(Fault::InvalidInput)?;
            Ok(safe_text(raw, 500))
        }).transpose()?;
        Ok(Self {
            id: id.trim_matches(|c: char| c == '\u{feff}' || (c != '\u{0085}' && c.is_whitespace())).into(),
            status: status.to_owned(),
            detail,
        })
    }

    /// The private Work writer may only persist this known flat patch.
    pub fn writer_patch(&self) -> Value {
        let mut patch = json!({"id":self.id,"status":self.status});
        if let Some(detail) = &self.detail { patch["detail"] = json!(detail); }
        patch
    }

    pub fn expected_plan(&self, previous: &Value) -> Result<Value> {
        let (revision, steps) = self.update(previous)?;
        Ok(json!({"revision":revision,"steps":steps}))
    }

    fn update(&self, previous: &Value) -> Result<(u64, Vec<Value>)> {
        let mut steps = normalize_steps(&previous["steps"])?;
        let revision = previous["revision"].as_u64().filter(|n| *n <= MAX_REVISION)
            .ok_or(Fault::InvalidTaskState)?;
        let step = steps.iter_mut().find(|s| s["id"] == self.id).ok_or(Fault::InvalidInput)?;
        let original = step.clone();
        step["status"] = json!(self.status);
        if let Some(detail) = &self.detail {
            if detail.is_empty() {
                step.as_object_mut().ok_or(Fault::Persistence)?.remove("detail");
            } else {
                step["detail"] = json!(detail);
            }
        }
        let revision = if *step == original { revision } else {
            revision.checked_add(1).filter(|n| *n <= MAX_REVISION)
                .ok_or(Fault::InvalidTaskState)?
        };
        Ok((revision, steps))
    }
}

fn progress(steps: &[Value]) -> (&'static str, String, Value) {
    let resolved = steps
        .iter()
        .filter(|v| v["status"] == "completed" || v["status"] == "skipped")
        .count();
    let active = ["in_progress", "blocked", "pending"]
        .iter()
        .find_map(|status| {
            steps
                .iter()
                .enumerate()
                .find(|(_, v)| v["status"] == *status)
        });
    let total = steps.len();
    let (stage, activity) = active.map_or_else(
        || {
            (
                "Plan complete",
                format!("{resolved} of {total} plan steps resolved"),
            )
        },
        |(i, step)| {
            let stage = if step["status"] == "blocked" {
                "Plan blocked"
            } else {
                "Following task plan"
            };
            (
                stage,
                format!(
                    "Step {} of {total}: {}",
                    i + 1,
                    step["title"].as_str().unwrap_or_default()
                ),
            )
        },
    );
    let percent = (200 * resolved + total) / (2 * total);
    let progress = json!({"mode":"determinate","completedUnits":resolved,"totalUnits":total,
        "percentage":percent,"source":"task_plan","label":safe_text(&activity,120)});
    (stage, activity, progress)
}

fn update_plan(
    tx: &Connection,
    scope: &Scope,
    mut row: Retained,
    steps: Vec<Value>,
    plan_activity: PlanActivity,
) -> Result<PlanResponse> {
    if row.value["status"] != "planning" {
        // First cut only admits human-authored changes to selected normal
        // planning Work. Never implicit-close Goal or write terminal state.
        return Err(Fault::InvalidTaskState);
    }
    let goal_key = format!("chatgpt_goal:{}", scope.work);
    if tx
        .query_row("SELECT 1 FROM state_meta WHERE key=?", [&goal_key], |r| {
            r.get::<_, i32>(0)
        })
        .optional()
        .map_err(|_| Fault::Persistence)?
        .is_some()
    {
        return Err(Fault::Unsupported);
    }
    let new_steps = Value::Array(steps);
    let current = &row.value["plan"];
    if current["steps"] == new_steps {
        return Ok(PlanResponse::without_event(
            json!({"ok":true,"work_id":scope.work,"plan":current,"message":"Task plan is unchanged."}),
        ));
    }
    let revision = current["revision"]
        .as_u64()
        .unwrap_or_default()
        .checked_add(1)
        .filter(|r| *r <= MAX_REVISION)
        .ok_or(Fault::InvalidTaskState)?;
    let steps = new_steps.as_array().ok_or(Fault::InvalidInput)?;
    let (stage, activity, progress) = progress(steps);
    let count = steps.len();
    let plan = json!({"revision":revision,"steps":new_steps});
    row.value["plan"] = plan.clone();
    row.value["progress"] = progress;
    row.value["currentStage"] = json!(stage);
    row.value["currentActivity"] = json!(safe_text(&activity, 500));
    row.value["lastTool"] = json!("relai_work");
    row.value["lastOutcome"] = json!("succeeded");
    let (now, iso): (i64, String) = tx.query_row(
        "SELECT CAST(unixepoch('subsec')*1000 AS INTEGER), strftime('%Y-%m-%dT%H:%M:%fZ','now')",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ).map_err(|_| Fault::Persistence)?;
    let updated = now.max(row.updated);
    if updated == now {
        row.value["updatedAt"] = json!(&iso);
    }
    #[cfg(target_os = "linux")]
    if plan_activity.0.is_some() {
        plan_event::eligible(tx, scope, &row)?;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = plan_activity;
    let serialized = serde_json::to_string(&row.value).map_err(|_| Fault::Persistence)?;
    if serialized.len() as i64 > MAX_ROW
        || tx
            .execute(
                "UPDATE task_history SET updated_at_ms=?1,payload=?2 WHERE id=?3 AND payload=?4",
                params![updated, serialized, scope.work, row.serialized],
            )
            .map_err(|_| Fault::Persistence)?
            != 1
    {
        return Err(Fault::Persistence);
    }
    let committed = retained(tx, scope).map_err(|_| Fault::Persistence)?;
    if committed.serialized != serialized {
        return Err(Fault::Persistence);
    }
    #[cfg(target_os = "linux")]
    let event_fence = plan_activity
        .0
        .map(|(fence, operation)| {
            plan_event::record_after_plan_cas(tx, scope, committed, fence, operation)
        })
        .transpose()?;
    let suffix = if count == 1 { "" } else { "s" };
    Ok(PlanResponse {
        reply: json!({"ok":true,"work_id":scope.work,"plan":plan,
                      "message":format!("Task plan updated with {count} step{suffix}.")}),
        #[cfg(target_os = "linux")]
        event_fence,
    })
}

fn safe_from(row: &Value, key: &str, cap: usize) -> Option<Value> {
    row[key]
        .as_str()
        .map(|v| safe_text(v, cap))
        .filter(|s| !s.is_empty())
        .map(Value::String)
}

fn copy_text(to: &mut Value, from: &Value, output: &str, source: &str, cap: usize) {
    if let Some(value) = safe_from(from, source, cap) {
        to[output] = value;
    }
}

fn plan_view(row: &Value) -> Result<Value> {
    let steps = normalize_steps(&row["plan"]["steps"])?;
    Ok(json!({"revision":row["plan"]["revision"],"steps":steps}))
}

fn status(scope: &Scope, row: &Value) -> Result<Value> {
    let mut task = json!({"plan":plan_view(row)?,"status":row["status"]});
    if let Some(goal) = safe_from(row, "objective", 500).or_else(|| safe_from(row, "title", 160)) {
        task["goal"] = goal;
    }
    if let Some(summary) =
        safe_from(row, "resultSummary", 2000).or_else(|| safe_from(row, "summary", 2000))
    {
        task["summary"] = summary;
    }
    if let Some(validation) =
        safe_from(row, "validationStatus", 40).or_else(|| safe_from(row, "validation", 40))
    {
        task["validation"] = validation;
    }
    let mut current = json!({});
    for (out, src, cap) in [
        ("stage", "currentStage", 200),
        ("activity", "currentActivity", 500),
        ("tool", "lastTool", 80),
        ("outcome", "lastOutcome", 40),
    ] {
        copy_text(&mut current, row, out, src, cap);
    }
    if row["status"] == "planning"
        && let Some(steps) = task["plan"]["steps"].as_array()
    {
        let (stage, activity, _) = progress(steps);
        current = json!({"stage":stage,"activity":safe_text(&activity,500),
            "tool":"relai_work","outcome":"succeeded"});
    }
    if !current.as_object().is_some_and(|o| o.is_empty()) {
        task["current"] = current;
    }
    Ok(
        json!({"ok":true,"work_id":scope.work,"workspace":null,"workspaceCount":0,
        "workspaceAliases":[],"operationsHasMore":false,"task":task}),
    )
}

fn stopped_goal(tx: &Connection, scope: &Scope, mode: Option<&str>) -> Result<Value> {
    let key = format!("chatgpt_goal:{}", scope.work);
    let raw: String = tx.query_row(
        "SELECT value FROM state_meta WHERE key=? AND length(CAST(value AS BLOB)) BETWEEN 1 AND 32768",
        [key], |r| r.get(0),
    ).optional().map_err(|_| Fault::Persistence)?.ok_or(Fault::GoalUnavailable)?;
    let goal: Value = serde_json::from_str(&raw).map_err(|_| Fault::GoalUnavailable)?;
    let retained_mode = goal["mode"]
        .as_str()
        .filter(|m| matches!(*m, "goal" | "loop"))
        .ok_or(Fault::GoalUnavailable)?;
    let state = goal["state"]
        .as_str()
        .filter(|s| {
            matches!(
                *s,
                "stopped" | "finished" | "cancelled" | "completed_unverified"
            )
        })
        .ok_or(Fault::GoalUnavailable)?;
    let strategy = goal["strategy"]
        .as_str()
        .filter(|s| matches!(*s, "fixed" | "adaptive"))
        .ok_or(Fault::GoalUnavailable)?;
    if goal["workId"] != scope.work
        || goal["owner"] != scope.owner
        || goal["tunnelId"] != ""
        || goal["active"] != false
        || !goal["binding"].is_null()
        || !goal["conversationId"]
            .as_str()
            .unwrap_or_default()
            .is_empty()
        || !goal["candidateConversationId"]
            .as_str()
            .unwrap_or_default()
            .is_empty()
        || mode.is_some_and(|v| v != retained_mode)
    {
        return Err(Fault::GoalUnavailable);
    }
    let count = |k: &str| {
        goal[k]
            .as_u64()
            .filter(|n| *n <= MAX_REVISION)
            .unwrap_or_default()
    };
    if count("revision") == 0 {
        return Err(Fault::GoalUnavailable);
    }
    let mut criteria = Vec::new();
    for item in goal["successCriteria"]
        .as_array()
        .into_iter()
        .flatten()
        .take(20)
    {
        let text = item.as_str().ok_or(Fault::GoalUnavailable)?;
        criteria.push(safe_text(text, 300));
    }
    Ok(json!({"ok":true,"work_id":scope.work,"goalActive":false,
        "modeAcknowledgement":{"requested":retained_mode,"effective":retained_mode,"readiness":state},
        "state":state,"mode":retained_mode,"strategy":strategy,
        "revision":count("revision"),"objective":safe_from(&goal,"objective",500).ok_or(Fault::GoalUnavailable)?,
        "successCriteria":criteria,"brief":safe_from(&goal,"brief",2000).unwrap_or(json!("")),
        "objectiveAchieved":goal["objectiveAchieved"] == true,
        "evaluatorState":safe_from(&goal,"evaluatorState",80).unwrap_or(json!(if strategy=="adaptive" {"pending"} else {"fixed"})),
        "lastDecision":null,"iterationCount":count("iterationCount"),
        "helperFailureCount":count("helperFailureCount"),"noProgressCount":count("noProgressCount"),
        "conversationId":null,"chatLink":{"state":"inactive"},"continuationCount":count("continuationCount"),
        "retryCount":count("retryCount"),"maxRetries":5}))
}

fn read_tx(db: &mut Connection, access: TransactionBehavior) -> Result<rusqlite::Transaction<'_>> {
    db.pragma_update(None, "trusted_schema", false)
        .map_err(|_| Fault::Persistence)?;
    let tx = db
        .transaction_with_behavior(access)
        .map_err(|_| Fault::Persistence)?;
    schema(&tx)?;
    Ok(tx)
}

#[derive(Default)]
struct PlanActivity<'a>(
    #[cfg(target_os = "linux")] Option<(&'a PlanEventFence, OwnedWorkInvocation)>,
    #[cfg(not(target_os = "linux"))] std::marker::PhantomData<&'a ()>,
);

struct PlanResponse {
    reply: Value,
    #[cfg(target_os = "linux")]
    event_fence: Option<PlanEventFence>,
}
impl PlanResponse {
    fn without_event(reply: Value) -> Self {
        Self {
            reply,
            #[cfg(target_os = "linux")]
            event_fence: None,
        }
    }
}

/// Dispatch only the scoped task portion of existing `relai_work` actions.
/// Router-level runtime metadata, transport and auth are outside this module.
/// The only write here is the explicit released whole-plan action.
pub fn call(db: &mut Connection, scope: &Scope, args: &Value) -> Result<Value> {
    call_impl(db, scope, args, None, None, PlanActivity::default()).map(|value| value.reply)
}

#[cfg(target_os = "linux")]
pub(crate) fn call_owned(
    db: &mut Connection,
    scope: &Scope,
    args: &Value,
    channel: WorkChannel,
    feedback: &PlanFeedback,
    activity: Option<(&PlanEventFence, OwnedWorkInvocation)>,
) -> Result<(Value, Option<PlanEventFence>)> {
    call_impl(
        db,
        scope,
        args,
        Some(channel),
        Some(feedback),
        PlanActivity(activity),
    )
    .map(|value| (value.reply, value.event_fence))
}

fn call_impl(
    db: &mut Connection,
    scope: &Scope,
    args: &Value,
    channel: Option<WorkChannel>,
    feedback: Option<&PlanFeedback>,
    activity: PlanActivity,
) -> Result<PlanResponse> {
    let obj = args.as_object().ok_or(Fault::InvalidInput)?;
    if args["work_id"].as_str() != Some(scope.work.as_str()) {
        return Err(Fault::WorkUnavailable);
    }
    let action = args["action"].as_str().ok_or(Fault::InvalidInput)?;
    let allowed: &[&str] = match action {
        "status" => &[
            "action",
            "work_id",
            "workspace",
            "detail",
            "maxResponseBytes",
        ],
        "plan" => &["action", "work_id", "workspace", "steps"],
        "goal_status" => &["action", "work_id", "workspace", "mode"],
        _ => return Err(Fault::Unsupported),
    };
    if obj.keys().any(|k| {
        !allowed.contains(&k.as_str())
            && !(action == "status"
                && channel.is_some()
                && operation_page::FIELDS.contains(&k.as_str()))
    }) || obj.get("workspace").is_some_and(|v| v.as_str() != Some(""))
        || obj
            .get("detail")
            .is_some_and(|v| v.as_str() != Some("compact"))
        || obj
            .get("mode")
            .is_some_and(|v| !matches!(v.as_str(), Some("goal" | "loop")))
    {
        return Err(Fault::InvalidInput);
    }
    let budget = status_budget::status_budget_field(args)?;
    let steps = if action == "plan" {
        Some(normalize_steps(&args["steps"])?)
    } else {
        None
    };
    let tx = read_tx(
        db,
        if steps.is_some() {
            TransactionBehavior::Immediate
        } else {
            TransactionBehavior::Deferred
        },
    )?;
    let row = retained(&tx, scope)?;
    let reply = match (action, steps) {
        ("status", None) => {
            if budget.is_some() {
                work_close::exact_normal(&tx, scope, &row.value)?;
                if !status_budget::eligible(&row.value) {
                    return Err(Fault::InvalidTaskState);
                }
            }
            let mut reply = status(scope, &row.value)?;
            if let Some(channel) = channel
                && operation_page::explicitly_requested(args)?
            {
                // Same admitted transaction. This Work-only role cannot
                // create a fallback; don't report an empty page if the exact
                // selected retained pair has an archive or unknown state.
                work_close::exact_normal(&tx, scope, &row.value)?;
                if !status_budget::eligible(&row.value) || !row.summary_archive_absent {
                    return Err(Fault::InvalidTaskState);
                }
                operation_page::project_empty(&mut reply, channel);
            }
            let persisted_capsule = row.value.get("contextSummary");
            if channel.is_some() && (persisted_capsule.is_some() || row.summary_context.is_some()) {
                // Same snapshot as the canonical row and normal-mode receipt.
                // A malformed, mismatched or unsanitized stored value must not
                // acquire a projection merely by claiming the same Work ID.
                work_close::exact_normal(&tx, scope, &row.value)?;
                let capsule = persisted_capsule.ok_or(Fault::WorkUnavailable)?;
                let text = host_capsule(capsule)
                    .map_err(|_| Fault::WorkUnavailable)?
                    .ok_or(Fault::WorkUnavailable)?;
                if !status_budget::eligible(&row.value)
                    || row.summary_context.as_ref() != Some(capsule)
                    || capsule.as_str() != Some(text.as_str())
                {
                    return Err(Fault::WorkUnavailable);
                }
                reply["task"]["hostContextSummary"] = json!(text);
            }
            if let Some(feedback) = feedback
                && feedback.may_project()
                && (row.value["status"] == "planning" || row.summary_terminal_matches)
                && status_budget::eligible(&row.value)
                && row.summary_archive_absent
                && work_close::exact_normal(&tx, scope, &row.value).is_ok()
            {
                // A matching exact plan from the admitted transaction, not a
                // global or retained activity read. Never repair a failed
                // authority check by returning stale positive feedback.
                feedback.project(&mut reply["task"], &row.value, row.updated);
            }
            Ok(PlanResponse::without_event(reply))
        }
        ("goal_status", None) => {
            let mut goal = stopped_goal(&tx, scope, args["mode"].as_str())?;
            // The released tool strips absent optional values, whereas the
            // Dashboard carries these same local fields as null.
            goal.as_object_mut()
                .ok_or(Fault::GoalUnavailable)?
                .retain(|_, v| !v.is_null());
            Ok(PlanResponse::without_event(goal))
        }
        ("plan", Some(steps)) => update_plan(&tx, scope, row, steps, activity),
        _ => Err(Fault::InvalidInput),
    }?;
    tx.commit().map_err(|_| Fault::Persistence)?;
    Ok(reply)
}

/// Selected fields of the released Dashboard session, without general activity
/// or diagnostics. The router can merge its independently scoped History view.
pub fn session(db: &mut Connection, scope: &Scope) -> Result<Value> {
    let tx = read_tx(db, TransactionBehavior::Deferred)?;
    let row = retained(&tx, scope)?;
    let task = &row.value;
    let mut view = json!({"id":scope.work,"taskId":scope.work,"sessionId":scope.work,
        "workspace":"","status":task["status"],"plan":plan_view(task)?,
        "completionKnown":task["completionKnown"] == true});
    for (k, cap) in [
        ("title", 160),
        ("objective", 500),
        ("currentStage", 200),
        ("currentActivity", 500),
        ("validation", 40),
        ("resultSummary", 2000),
        ("endReason", 80),
    ] {
        copy_text(&mut view, task, k, k, cap);
    }
    if let Some(steps) = view["plan"]["steps"].as_array()
        && view["status"] == "planning"
    {
        view["progress"] = progress(steps).2;
    } else if let Some(progress) = work_close::terminal_progress(task) {
        view["progress"] = progress;
    }
    if let Ok(goal) = stopped_goal(&tx, scope, None) {
        view["goalMode"] = goal;
    }
    tx.commit().map_err(|_| Fault::Persistence)?;
    Ok(view)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    #[test]
    fn exact_whole_plan_wire_normalization_accepts_fifty_optional_ids() {
        let items = (1..=50)
            .map(|i| json!({"title":format!("Manual row {i}"),"status":"pending"}))
            .collect();
        let out = normalize_steps(&Value::Array(items)).unwrap();
        assert_eq!(out.len(), 50);
        assert_eq!(out[0]["id"], "step-1");
        assert_eq!(out[49]["id"], "step-50");
        assert_eq!(
            normalize_steps(&json!([{"title":"", "status":"pending"}])),
            Err(Fault::InvalidInput)
        );
        assert_eq!(
            normalize_steps(&json!([{"title":"row", "status":"running"}])),
            Err(Fault::InvalidInput)
        );
        assert_eq!(
            normalize_steps(&json!([{"title":"row", "status":"pending","command":"ignored?"}])),
            Err(Fault::InvalidInput)
        );
    }

    // This is opt-in so default Cargo tests are not allowed to find or open
    // a local product profile. The replay supplies only fresh owned copies.
    #[test]
    #[ignore = "requires explicit private disposable copies from replay-release-work.mjs"]
    fn pinned_release_manual_work_and_stopped_goal() {
        let root = PathBuf::from(std::env::var_os("RELAI_RELEASE_WORK_REPLAY").unwrap());
        let read = |name: &str| fs::read(root.join(name)).unwrap();
        let oracle: Value = serde_json::from_slice(&read("oracle.json")).unwrap();
        let owner = oracle["owner"].as_str().unwrap();
        let work = oracle["work"].as_str().unwrap();
        let scope = Scope::projectless(owner, work).unwrap();
        let other = Scope::projectless(&URL_SAFE_NO_PAD.encode([91_u8; 32]), work).unwrap();
        let open = |name: &str| {
            Connection::open_with_flags(
                root.join(name),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
                    | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )
            .unwrap()
        };
        let bytes = |name: &str| fs::read(Path::new(&root).join(name)).unwrap();
        let simple = |action| json!({"action":action,"work_id":work});
        let mut db = open("work-copy.sqlite");
        let before = bytes("work-copy.sqlite");
        assert_eq!(
            call(&mut db, &other, &simple("status")),
            Err(Fault::WorkUnavailable)
        );
        assert_eq!(
            call(&mut db, &scope, &simple("goal_status")),
            Err(Fault::GoalUnavailable)
        );
        assert_eq!(
            call(&mut db, &scope, &simple("goal_resume")),
            Err(Fault::Unsupported)
        );
        assert_eq!(
            call(
                &mut db,
                &scope,
                &json!({"action":"plan","work_id":"foreign","steps":oracle["steps"]})
            ),
            Err(Fault::WorkUnavailable)
        );
        assert_eq!(bytes("work-copy.sqlite"), before);
        let mut task = call(&mut db, &scope, &simple("status")).unwrap()["task"].clone();
        assert_eq!(task, oracle["before"]);

        let steps = json!({"action":"plan","work_id":work,"steps":oracle["steps"]});
        let changed = call(&mut db, &scope, &steps).unwrap();
        assert_eq!(changed, oracle["changed"]);
        let committed = bytes("work-copy.sqlite");
        assert_eq!(call(&mut db, &scope, &steps).unwrap(), oracle["duplicate"]);
        assert_eq!(bytes("work-copy.sqlite"), committed);
        drop(db);

        let mut db = open("work-copy.sqlite");
        task = call(&mut db, &scope, &simple("status")).unwrap()["task"].clone();
        assert_eq!(task, oracle["after"]);
        let view = session(&mut db, &scope).unwrap();
        for field in [
            "id",
            "status",
            "title",
            "objective",
            "currentStage",
            "currentActivity",
            "plan",
            "progress",
        ] {
            assert_eq!(view[field], oracle["session"][field], "{field}");
        }
        assert!(view.get("goalMode").is_none());
        assert_eq!(bytes("work-copy.sqlite"), committed);
        let mut rollback = open("rollback-copy.sqlite");
        rollback
            .execute_batch("DROP TRIGGER task_history_summaries_after_update;")
            .unwrap();
        let locked = bytes("rollback-copy.sqlite");
        assert!(call(&mut rollback, &scope, &steps).is_err());
        assert_eq!(bytes("rollback-copy.sqlite"), locked);
        assert_eq!(
            call(&mut rollback, &scope, &simple("status")).unwrap()["task"],
            oracle["before"]
        );

        let mut goal = open("goal-copy.sqlite");
        let goal_before = bytes("goal-copy.sqlite");
        assert_eq!(
            call(&mut goal, &scope, &simple("goal_status")).unwrap(),
            oracle["goal"]
        );
        assert_eq!(
            call(&mut goal, &other, &simple("goal_status")),
            Err(Fault::WorkUnavailable)
        );
        assert_eq!(call(&mut goal, &scope, &steps), Err(Fault::Unsupported));
        let mut dashboard_goal = oracle["goal"].clone();
        dashboard_goal["lastDecision"] = Value::Null;
        dashboard_goal["conversationId"] = Value::Null;
        assert_eq!(
            session(&mut goal, &scope).unwrap()["goalMode"],
            dashboard_goal
        );
        assert_eq!(bytes("goal-copy.sqlite"), goal_before);
    }
}
