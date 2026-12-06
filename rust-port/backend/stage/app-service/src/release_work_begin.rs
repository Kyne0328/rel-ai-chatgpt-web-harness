//! Explicit normal Work begin, against the existing 1.3.0 durable schema.
use super::{
    Fault, PlanFeedback, Result, Retained, Scope, normalize_steps, plan_view, progress, read_tx,
    retained, safe_text,
};
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::LazyLock;

const RULES: [(&str, u32, &str); 10] = [
    ("review", 6, r"\b(review|audit|assess|evaluate)\b"),
    (
        "investigation",
        6,
        r"\b(investigat|diagnos|analy[sz]e|explain|trace|understand|inspect)\w*\b",
    ),
    (
        "migration",
        5,
        r"\b(migrat(?:e|ion)|hard cutover|cutover|upgrade)\b",
    ),
    (
        "bugfix",
        5,
        r"\b(fix|bug|broken|failing|failure|error|regression|crash|incorrect|wrong)\w*\b",
    ),
    (
        "refactor",
        5,
        r"\b(refactor|restructure|reorganize|decouple|consolidate|single source of truth|deduplicat)\w*\b",
    ),
    (
        "cleanup",
        5,
        r"\b(cleanup|clean up|remove (?:dead|stale|unused)|residue|simplif(?:y|ication))\b",
    ),
    (
        "documentation",
        5,
        r"\b(documentation|docs?|readme|changelog)\b",
    ),
    ("release", 5, r"\b(release|publish|ship|distribution)\b"),
    (
        "performance",
        4,
        r"\b(performance|optimi[sz]e|latency|throughput|hot[- ]?path|faster|speed up)\w*\b",
    ),
    (
        "feature",
        3,
        r"\b(add|implement|create|introduce|support|feature|build)\w*\b",
    ),
];

fn intent(objective: &str) -> &'static str {
    if objective.is_empty() {
        return "auto";
    }
    static SCORING: LazyLock<[(Regex, &'static str, u32); RULES.len()]> = LazyLock::new(|| {
        RULES.map(|(name, weight, pattern)| {
            (
                Regex::new(&format!("(?-u:{pattern})")).expect("fixed release regex"),
                name,
                weight,
            )
        })
    });
    let value = objective.to_lowercase();
    let mut top = ("other", 0);
    for (regex, name, weight) in SCORING.iter() {
        let score = regex.find_iter(&value).count() * *weight as usize;
        if score > top.1 {
            top = (name, score);
        }
    }
    top.0
}

fn prefix(raw: &str, max: usize) -> String {
    let mut units = 0;
    raw.chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= max
        })
        .collect()
}

fn sentence_title(objective: &str) -> Option<String> {
    let bounded = safe_text(objective, 100);
    let boundary = bounded
        .char_indices()
        .zip(bounded.chars().skip(1))
        .find(|((_, ch), next)| matches!(ch, '.' | '!' | '?') && next.is_whitespace())
        .map(|((index, _), _)| index)
        .unwrap_or(bounded.len());
    let clean = safe_text(bounded[..boundary].trim_end_matches(['.', '!', '?']), 100);
    let mut text = clean.chars();
    let first = text.next()?;
    Some(first.to_uppercase().chain(text).collect())
}

struct Begin {
    title: Option<String>,
    objective: Option<String>,
    intent: &'static str,
    context_summary: Option<String>,
    plan: Value,
}

impl Begin {
    fn parse(args: &Value, owned_capsule: bool) -> Result<Self> {
        let obj = args.as_object().ok_or(Fault::InvalidInput)?;
        if args["action"] != "begin"
            || obj.keys().any(|k| {
                !(owned_capsule && k == "contextSummary")
                    && !matches!(
                        k.as_str(),
                        "action"
                            | "workspace"
                            | "title"
                            | "objective"
                            | "steps"
                            | "mode"
                            | "goal"
                            | "bootstrap"
                    )
            })
            || obj.get("workspace").is_some_and(|v| v.as_str() != Some(""))
            || obj
                .get("bootstrap")
                .is_some_and(|v| !matches!(v.as_str(), Some("none" | "compact" | "full")))
        {
            return Err(Fault::InvalidInput);
        }
        if obj
            .get("mode")
            .is_some_and(|v| v.as_str() != Some("normal"))
            || obj.get("goal").is_some_and(|v| v.as_bool() != Some(false))
        {
            return Err(Fault::Unsupported);
        }
        let text = |name, cap| {
            obj.get(name)
                .map(|raw| {
                    let raw = raw
                        .as_str()
                        .filter(|s| (1..=cap).contains(&s.encode_utf16().count()))
                        .ok_or(Fault::InvalidInput)?;
                    let safe = safe_text(raw, cap);
                    if safe.is_empty() {
                        Err(Fault::InvalidInput)
                    } else {
                        Ok(safe)
                    }
                })
                .transpose()
        };
        let title = text("title", 100)?;
        let objective = text("objective", 500)?;
        let intent = intent(objective.as_deref().unwrap_or_default());
        let context_summary = obj
            .get("contextSummary")
            .map(super::host_capsule)
            .transpose()?
            .flatten();
        let steps = if let Some(steps) = obj.get("steps") {
            normalize_steps(steps)?
        } else {
            let step_title = prefix(
                title
                    .as_deref()
                    .or(objective.as_deref())
                    .unwrap_or("Complete requested work"),
                300,
            );
            let mut step = json!({"id":"goal","title":step_title,"status":"in_progress"});
            if let Some(detail) = objective.as_deref().filter(|v| *v != step_title) {
                step["detail"] = json!(detail);
            }
            vec![step]
        };
        Ok(Self {
            title,
            objective,
            intent,
            context_summary,
            plan: json!({"revision": 1,"steps":steps}),
        })
    }

    fn authored_title(&self) -> Option<&str> {
        self.title.as_deref().filter(|s| {
            !matches!(
                s.to_ascii_lowercase().as_str(),
                "task"
                    | "request"
                    | "tool call"
                    | "mcp operation"
                    | "rel.ai task"
                    | "workspace task"
            )
        })
    }

    fn durable_title(&self) -> String {
        self.authored_title()
            .map(str::to_owned)
            .or_else(|| self.objective.as_deref().and_then(sentence_title))
            .unwrap_or_else(|| "Starting logical task".into())
    }

    fn reply(&self, scope: &Scope, plan: Value) -> Value {
        let mut reply = json!({
            "ok": true, "work_id": scope.work, "status": "planning", "identity": "work_session",
            "intent": self.intent, "modeAcknowledgement": {"requested":"normal","effective":"normal","readiness":"ready"},
            "nextAction": format!(
                "Use work_id \"{}\" for this goal. No project is bound yet; keep the durable plan updated and name an authorized workspace on the first project operation if one becomes necessary.",
                scope.work
            ),
            "plan":plan,
        });
        if let Some(title) = &self.title {
            reply["title"] = json!(title);
        }
        if let Some(objective) = &self.objective {
            reply["objective"] = json!(objective);
        }
        reply
    }
}

/// Sanitized labels are already bounded by the normal Begin parser. Hold
/// only their digests, in the live attachment, to reject even late retries.
#[derive(Clone, Copy)]
pub(crate) struct OwnedBeginLabels {
    aliases: [Option<[u8; 32]>; 2],
    explicit: bool,
}

impl OwnedBeginLabels {
    fn from(input: &Begin) -> Self {
        let digest = |value: &str| {
            let mut h = Sha256::new();
            h.update(b"relai-owned-begin-label-v1\0");
            h.update(value.to_lowercase());
            Some(h.finalize().into())
        };
        Self {
            aliases: [
                digest(&input.durable_title()),
                input.objective.as_deref().and_then(digest),
            ],
            explicit: input
                .authored_title()
                .is_some_and(|name| !name.eq_ignore_ascii_case("starting logical task"))
                || input.objective.is_some(),
        }
    }

    fn has_prior_alias(&self, prior: &Self) -> bool {
        self.aliases
            .iter()
            .flatten()
            .any(|alias| prior.aliases.iter().flatten().any(|other| alias == other))
    }
}

pub(super) fn existing_mode(db: &Connection, key: &str) -> Result<Option<Value>> {
    let raw: Option<String> = db
        .query_row(
            "SELECT CASE WHEN length(CAST(value AS BLOB))<=4096 THEN value ELSE '!' END FROM state_meta WHERE key=?",
            [key],
            |r| r.get(0),
        )
        .optional()
        .map_err(|_| Fault::Persistence)?;
    raw.map(|v| serde_json::from_str(&v).map_err(|_| Fault::Persistence))
        .transpose()
}

/// Handle the released `relai_work` `begin` action. The trusted router must
/// explicitly reserve/select the normal Work ID in the exact owner scope.
/// The user wire does not accept a work_id or supply ID/ownership authority.
pub fn begin(db: &mut Connection, scope: &Scope, args: &Value) -> Result<Value> {
    begin_impl(db, scope, Begin::parse(args, false)?, false, None)
}

/// Only the independently admitted ordinary Work attachment uses this field;
/// the generic retained-state APIs do not receive or read it.
pub(crate) fn begin_owned(
    db: &mut Connection,
    scope: &Scope,
    args: &Value,
) -> Result<(Value, OwnedBeginLabels)> {
    let input = Begin::parse(args, true)?;
    let labels = OwnedBeginLabels::from(&input);
    let reply = begin_impl(db, scope, input, true, None)?;
    Ok((reply, labels))
}

/// A genuinely new named Work can replace only this attachment's existing,
/// unaltered, locally closed ordinary Work. No retained lookup or enrollment.
pub(crate) fn begin_owned_next(
    db: &mut Connection,
    scope: &Scope,
    args: &Value,
    prior: &Scope,
    feedback: &PlanFeedback,
    prior_labels: &[OwnedBeginLabels],
) -> Result<Option<(Value, OwnedBeginLabels)>> {
    const MAX_SELECTIONS: usize = 32;
    if !feedback.has_confirmed_close()
        || prior_labels.is_empty()
        || prior_labels.len() >= MAX_SELECTIONS
    {
        return Ok(None);
    }
    let Ok(input) = Begin::parse(args, true) else {
        return Ok(None);
    };
    let labels = OwnedBeginLabels::from(&input);
    if !labels.explicit || prior_labels.iter().any(|past| labels.has_prior_alias(past)) {
        return Ok(None);
    }
    match begin_impl(db, scope, input, true, Some((prior, feedback))) {
        Ok(reply) => Ok(Some((reply, labels))),
        Err(Fault::WorkUnavailable | Fault::Unsupported) => Ok(None),
        Err(fault) => Err(fault),
    }
}

/// Read back the already selected, originally acknowledged normal Begin.
/// The held router must supply the same-owner request/attachment proof;
/// this function never selects/searches work, enrolls or writes a record.
pub(crate) fn recover_owned_begin(
    db: &mut Connection,
    scope: &Scope,
    args: &Value,
    feedback: &super::PlanFeedback,
) -> Result<Value> {
    let input = Begin::parse(args, true)?;
    let tx = read_tx(db, TransactionBehavior::Deferred)?;
    let row = retained(&tx, scope)?;
    super::work_close::exact_normal(&tx, scope, &row.value)?;
    let goal_link = format!("chatgpt_goal_link:{}", scope.work);
    let linked: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM state_meta WHERE key=?)",
            [&goal_link],
            |r| r.get(0),
        )
        .map_err(|_| Fault::Persistence)?;
    let expected_capsule = input.context_summary.as_deref().map(|s| json!(s));
    if linked
        || row.value["status"] != "planning"
        || !super::status_budget::eligible(&row.value)
        || !row.summary_archive_absent
        || row.value["title"] != input.durable_title()
        || row.value["objective"] != input.objective.as_deref().unwrap_or_default()
        || row.value.get("contextSummary") != expected_capsule.as_ref()
        || row.summary_context.as_ref() != expected_capsule.as_ref()
    {
        return Err(Fault::WorkUnavailable);
    }
    let mut reply = input.reply(scope, plan_view(&row.value)?);
    let mut recovered = super::status(scope, &row.value)?
        .as_object_mut()
        .and_then(|obj| obj.remove("task"))
        .ok_or(Fault::WorkUnavailable)?;
    // The actual start handler supplies compact facts from its live normal
    // planning capture, not the later status-only `not_run` validation key.
    recovered
        .as_object_mut()
        .ok_or(Fault::WorkUnavailable)?
        .remove("validation");
    if let Some(capsule) = expected_capsule {
        recovered["hostContextSummary"] = capsule;
    }
    feedback.project(&mut recovered, &row.value, row.updated);
    reply["bootstrap"] = json!({"recoveredTask":recovered});
    tx.commit().map_err(|_| Fault::Persistence)?;
    Ok(reply)
}

fn verified_closed(
    tx: &Connection,
    prior: &Scope,
    feedback: &PlanFeedback,
) -> Result<(Retained, Value)> {
    let row = retained(tx, prior)?;
    super::work_close::exact_normal(tx, prior, &row.value)?;
    let link = format!("chatgpt_goal_link:{}", prior.work);
    let linked: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM state_meta WHERE key=?)",
            [link],
            |r| r.get(0),
        )
        .map_err(|_| Fault::Persistence)?;
    let mode =
        existing_mode(tx, &format!("work_mode:{}", prior.work))?.ok_or(Fault::WorkUnavailable)?;
    if linked
        || !row.summary_terminal_matches
        || !row.summary_archive_absent
        || !super::operation_page::archive_absent(&row.value)
        || !feedback.confirms_same_close(&row)
    {
        return Err(Fault::WorkUnavailable);
    }
    Ok((row, mode))
}

fn begin_impl(
    db: &mut Connection,
    scope: &Scope,
    input: Begin,
    owned_capsule: bool,
    rollover: Option<(&Scope, &PlanFeedback)>,
) -> Result<Value> {
    let tx = read_tx(db, TransactionBehavior::Immediate)?;
    let key = format!("work_mode:{}", scope.work);
    let goal = format!("chatgpt_goal:{}", scope.work);
    let has = |key: &str, state: bool| -> Result<bool> {
        let sql = if state {
            "SELECT 1 FROM state_meta WHERE key=?"
        } else {
            "SELECT 1 FROM task_history WHERE id=?"
        };
        tx.query_row(sql, [key], |r| r.get::<_, i64>(0))
            .optional()
            .map(|row| row.is_some())
            .map_err(|_| Fault::Persistence)
    };
    let previous = rollover
        .map(|(prior, feedback)| {
            if prior.owner != scope.owner || prior.work == scope.work {
                return Err(Fault::WorkUnavailable);
            }
            verified_closed(&tx, prior, feedback)
        })
        .transpose()?;
    if has(&goal, true)?
        || (owned_capsule && has(&format!("chatgpt_goal_link:{}", scope.work), true)?)
    {
        return Err(Fault::WorkUnavailable);
    }
    if has(&scope.work, false)? {
        // Attachment Begin always mints a truly new owned row. Its exact
        // active retry has a separate deferred reader, never this write.
        if owned_capsule {
            return Err(Fault::WorkUnavailable);
        }
        let row = retained(&tx, scope)?;
        let mode = existing_mode(&tx, &key)?.ok_or(Fault::WorkUnavailable)?;
        if mode["workId"] != scope.work
            || mode["owner"] != scope.owner
            || mode["requestedMode"] != "normal"
            || mode["acceptedAt"].as_i64().is_none_or(|n| n < 1)
            || row.value["status"] != "planning"
            || row.value["title"] != input.durable_title()
            || row.value["objective"] != input.objective.as_deref().unwrap_or_default()
        {
            return Err(Fault::WorkUnavailable);
        }
        // A retry never resets a progressed plan or rewrites its normal mode.
        let reply = input.reply(scope, plan_view(&row.value)?);
        tx.commit().map_err(|_| Fault::Persistence)?;
        return Ok(reply);
    }
    if has(&key, true)? {
        return Err(Fault::WorkUnavailable);
    }
    let (millis, iso): (i64,String) = tx.query_row(
        "SELECT CAST(unixepoch('subsec')*1000 AS INTEGER), strftime('%Y-%m-%dT%H:%M:%fZ','now')",
        [], |r| Ok((r.get(0)?, r.get(1)?)),
    ).map_err(|_| Fault::Persistence)?;
    let (stage, activity, progress) =
        progress(input.plan["steps"].as_array().ok_or(Fault::InvalidInput)?);
    let mut row = json!({
        "version":3,"id":scope.work,"taskId":scope.work,"sessionId":scope.work,
        "workspace":"","principalFingerprint":scope.owner,"title":input.durable_title(),
        "objective":input.objective.as_deref().unwrap_or_default(),"intent":input.intent,
        "status":"planning","state":"waiting","validation":"not_run","completionKnown":false,
        "plan":input.plan,"progress":progress,"currentStage":stage,"currentActivity":safe_text(&activity,500),
        "lastTool":"work.begin","lastOutcome":"succeeded","startedAt":millis,"startedAtIso":iso,
        "createdAt":iso,"updatedAt":iso,"lastActivityAt":iso,"activeCalls":0,"correlation":{},
        "events":[],"currentOperations":[],"changedFiles":[],"changedFileCount":0,
    });
    if let Some(context_summary) = input.context_summary.as_ref() {
        row["contextSummary"] = json!(context_summary);
    }
    let approval = json!({"workId":scope.work,"owner":scope.owner,"requestedMode":"normal","acceptedAt":millis});
    let raw = serde_json::to_string(&row).map_err(|_| Fault::Persistence)?;
    let mode = serde_json::to_string(&approval).map_err(|_| Fault::Persistence)?;
    if tx
        .execute(
            "INSERT INTO task_history(id,updated_at_ms,payload) VALUES(?,?,?)",
            params![scope.work, millis, raw],
        )
        .map_err(|_| Fault::Persistence)?
        != 1
        || tx
            .execute(
                "INSERT INTO state_meta(key,value) VALUES(?,?)",
                params![key, mode],
            )
            .map_err(|_| Fault::Persistence)?
            != 1
        || {
            let confirmed = retained(&tx, scope).map_err(|_| Fault::Persistence)?;
            confirmed.serialized != raw
                || (owned_capsule
                    && confirmed.summary_context.as_ref() != row.get("contextSummary"))
        }
        || existing_mode(&tx, &key)? != Some(approval)
    {
        return Err(Fault::Persistence);
    }
    if let Some(((prior, feedback), (before, mode))) = rollover.zip(previous) {
        let (after, after_mode) =
            verified_closed(&tx, prior, feedback).map_err(|_| Fault::Persistence)?;
        if before.serialized != after.serialized
            || before.summary_serialized != after.summary_serialized
            || mode != after_mode
        {
            return Err(Fault::Persistence);
        }
    }
    let reply = input.reply(scope, plan_view(&row)?);
    tx.commit().map_err(|_| Fault::Persistence)?;
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    #[test]
    fn explicit_begin_does_not_accept_task_authority_or_goal_modes() {
        for args in [
            json!({"action":"begin","work_id":"not-an-input"}),
            json!({"action":"begin","workspace":"not-projectless"}),
            json!({"action":"begin","mode":"goal"}),
            json!({"action":"begin","mode":"loop"}),
            json!({"action":"begin","goal":true}),
            json!({"action":"begin","steps":[]}),
        ] {
            assert!(Begin::parse(&args, false).is_err());
        }
        assert!(Begin::parse(&json!({"action":"begin","goal":false}), false).is_ok());
        assert_eq!(intent("Fix this failing test and document it"), "bugfix");
        assert_eq!(intent("Review and inspect these rows"), "review");
        assert_eq!(intent(""), "auto");
    }

    #[test]
    #[ignore = "needs the private 1.3.0 SQLite copy created by replay-release-work-begin.mjs"]
    fn released_begin_durable_status_plan_and_rollback() {
        let root = PathBuf::from(std::env::var_os("RELAI_RELEASE_WORK_BEGIN_REPLAY").unwrap());
        let state = root.join("owned/durable-state.sqlite");
        let open = |path: &PathBuf| {
            Connection::open_with_flags(
                path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
                    | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )
            .unwrap()
        };
        let oracle: Value =
            serde_json::from_slice(&fs::read(root.join("begin-oracle.json")).unwrap()).unwrap();
        let owner = oracle["owner"].as_str().unwrap();
        let mut db = open(&state);
        for case in oracle["cases"].as_array().unwrap() {
            let id = case["reply"]["work_id"].as_str().unwrap();
            let scope = Scope::projectless(owner, id).unwrap();
            assert_eq!(
                begin(&mut db, &scope, &case["args"]).unwrap(),
                case["reply"]
            );
            assert_eq!(
                super::super::call(&mut db, &scope, &json!({"action":"status","work_id":id}))
                    .unwrap()["task"],
                case["task"]
            );
            let before = fs::read(&state).unwrap();
            assert_eq!(
                begin(&mut db, &scope, &case["args"]).unwrap(),
                case["reply"]
            );
            assert_eq!(fs::read(&state).unwrap(), before);
            assert!(
                begin(
                    &mut db,
                    &scope,
                    &json!({"action":"begin","title":"Different scope intent"})
                )
                .is_err()
            );
            assert_eq!(fs::read(&state).unwrap(), before);
        }
        let first = &oracle["cases"][0];
        let id = first["reply"]["work_id"].as_str().unwrap();
        let scope = Scope::projectless(owner, id).unwrap();
        let changed = super::super::call(
            &mut db,
            &scope,
            &json!({"action":"plan","work_id":id,"steps":oracle["replacement"]}),
        )
        .unwrap();
        assert_eq!(changed, oracle["changed"]);
        let changed_copy = fs::read(&state).unwrap();
        drop(db);
        let mut db = open(&state);
        let reuse = begin(&mut db, &scope, &first["args"]).unwrap();
        assert_eq!(reuse["plan"], changed["plan"]);
        assert_eq!(fs::read(&state).unwrap(), changed_copy);
        drop(db);

        let rollback = root.join("rollback.sqlite");
        let mut db = open(&rollback);
        db.execute_batch("DROP TRIGGER task_history_summaries_after_insert;")
            .unwrap();
        let old = fs::read(&rollback).unwrap();
        assert_eq!(
            begin(&mut db, &scope, &first["args"]),
            Err(Fault::Persistence)
        );
        assert_eq!(fs::read(&rollback).unwrap(), old);
    }
}
