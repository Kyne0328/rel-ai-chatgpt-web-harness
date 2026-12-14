//! Goal controls share one verified read-only observation. Only Pause,
//! Stop, explicit Resume and Update can propose a bounded change through the host's
//! synchronous Goal writer. No database transaction spans the private round trip.
use super::{LiveReadProfile, requested_work, work_history::revision};
use crate::installed_action_protocol::{
    EffectChannel, InstalledAction, InstalledPreparedAction, InstalledPreparedScope, WorkPhase,
};
use relai_work::read_authority::{Connection, PENDING_PREFIX, fingerprint_valid};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::time::{SystemTime, UNIX_EPOCH};

const STALE: &str = "TASK_HISTORY_UNAVAILABLE";
const MISSING: &str = "GOAL_NOT_FOUND";
const INVALID: &str = "INVALID_TASK_INPUT";
const MAX_SAFE: u64 = 9_007_199_254_740_991;
const ROW_BYTES: i64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq)]
enum Control {
    Status,
    Pause,
    Stop,
    Resume,
    Update,
}

struct Status {
    id: String,
    alias: String,
    principal: String,
    mode: Option<String>,
    connector: bool,
    control: Control,
    conversation_id: Option<String>,
    update: Map<String, Value>,
}

impl LiveReadProfile {
    pub fn prepare_goal_control(
        self,
        args: &Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
        connector: bool,
    ) -> Result<InstalledAction, &'static str> {
        let status = Status::parse(args, principal, &aliases, connector)?;
        let scope = InstalledPreparedScope {
            workspace_alias: status.alias.clone(),
            work_phase: WorkPhase::Host,
            work_id: Some(status.id.clone()),
            clear_revision: None,
        };
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope,
            execute: Box::new(move |_, channel| {
                self.with_actor(true, &status.principal, &aliases, connector, |actor, _| {
                    let db = actor.work_db.as_deref_mut().ok_or(STALE)?;
                    channel.started()?;
                    if status.control != Control::Status {
                        status.mutate(db, channel)
                    } else {
                        status.read(db)
                    }
                })
            }),
        }))
    }
}

// Compare the authorization, plan and Goal/link generation, not volatile
// activity counters written by the surrounding Work audit.
#[derive(PartialEq)]
struct Observation {
    epoch: String,
    terminal: bool,
    plan: Value,
    goal: Value,
    link: Value,
    fence: String,
    goal_hash: String,
    initial_objective: String,
}

impl Status {
    fn conversation_id(value: &str) -> bool {
        value.len() == 36
            && value.bytes().enumerate().all(|(i, c)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    c == b'-'
                } else {
                    c.is_ascii_hexdigit()
                }
            })
    }

    fn parse(
        args: &Map<String, Value>,
        principal: &str,
        aliases: &BTreeSet<String>,
        connector: bool,
    ) -> Result<Self, &'static str> {
        let updating = args.get("action").and_then(Value::as_str) == Some("goal_update");
        let mut update = Map::new();
        for key in ["objective", "brief", "strategy", "successCriteria"] {
            if let Some(value) = args.get(key) {
                if !updating {
                    return Err(INVALID);
                }
                update.insert(key.into(), value.clone());
            }
        }
        if args.keys().any(|k| {
            !matches!(
                k.as_str(),
                "action" | "workspace" | "work_id" | "mode" | "conversationId"
            ) && !update.contains_key(k)
        }) {
            return Err(INVALID);
        }
        let control = match args.get("action").and_then(Value::as_str) {
            Some("goal_status") => Control::Status,
            Some("goal_pause") => Control::Pause,
            Some("goal_stop") => Control::Stop,
            Some("goal_resume") => Control::Resume,
            Some("goal_update") => Control::Update,
            _ => return Err(INVALID),
        };
        // The existing public URL parser normalizes an explicit candidate.
        // No other control may carry a chat identity or a reactivation grant.
        let conversation_id = match args.get("conversationId") {
            None => None,
            Some(Value::String(id)) if control == Control::Resume && Self::conversation_id(id) => {
                Some(id.clone())
            }
            _ => return Err(INVALID),
        };
        let id = requested_work(args)?.ok_or(INVALID)?;
        if id.encode_utf16().count() > 200 || id.chars().any(|c| c <= '\u{1f}' || c == '\u{7f}') {
            return Err(INVALID);
        }
        let alias = args
            .get("workspace")
            .and_then(Value::as_str)
            .ok_or(INVALID)?;
        if !fingerprint_valid(principal) || (!alias.is_empty() && !aliases.contains(alias)) {
            return Err("AUTHORIZATION_DENIED");
        }
        let mode = args
            .get("mode")
            .map(|value| {
                value
                    .as_str()
                    .filter(|m| matches!(*m, "goal" | "loop"))
                    .map(str::to_owned)
                    .ok_or(INVALID)
            })
            .transpose()?;
        Ok(Self {
            id: id.into(),
            alias: alias.into(),
            principal: principal.into(),
            mode,
            connector,
            control,
            conversation_id,
            update,
        })
    }

    fn observe(&self, db: &mut Connection) -> Result<Observation, &'static str> {
        let tx = db.transaction().map_err(|_| STALE)?;
        let epoch = revision(&tx)?;
        // Read the same Work and current Goal/link together. Both projectless
        // and terminal Work support this operation; no live Read seal is minted.
        let (task, summary, status, raw, link) = tx
            .query_row(
                "SELECT h.payload, s.payload, s.status, g.value, l.value
             FROM task_history h JOIN task_history_summaries s ON s.id=h.id
             LEFT JOIN state_meta g ON g.key='chatgpt_goal:' || h.id
             LEFT JOIN state_meta l ON l.key='chatgpt_goal_link:' || h.id
             WHERE h.id=?1 AND s.workspace=?2 AND h.updated_at_ms=s.updated_at_ms
               AND NOT EXISTS (SELECT 1 FROM state_meta WHERE key=?3)
               AND length(CAST(h.payload AS BLOB)) BETWEEN 1 AND ?4
               AND length(CAST(s.payload AS BLOB)) BETWEEN 1 AND ?4
               AND (g.value IS NULL OR length(CAST(g.value AS BLOB)) BETWEEN 1 AND ?4)
               AND (l.value IS NULL OR length(CAST(l.value AS BLOB)) BETWEEN 1 AND ?4)",
                (
                    &self.id,
                    &self.alias,
                    format!("{PENDING_PREFIX}{}", self.id),
                    ROW_BYTES,
                ),
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, Option<String>>(4)?,
                    ))
                },
            )
            .map_err(|_| STALE)?;
        // Bind the already verified records, not a host-selected task or
        // claim. JSON strings cannot contain a literal NUL separator.
        let (fence, goal_hash) = if self.control != Control::Status {
            let row = match raw.as_deref() {
                Some(row) => row,
                None if self.control == Control::Update => "",
                None => return Err(MISSING),
            };
            let mut hash = Sha256::new();
            for text in [&*task, &*summary, row, link.as_deref().unwrap_or_default()] {
                hash.update(text.as_bytes());
                hash.update([0]);
            }
            (
                format!("{:x}", hash.finalize()),
                format!("{:x}", Sha256::digest(row.as_bytes())),
            )
        } else {
            (String::new(), String::new())
        };
        let parse = |s: &str| serde_json::from_str::<Value>(s).map_err(|_| STALE);
        let task = parse(&task)?;
        let summary = parse(&summary)?;
        for row in [&task, &summary] {
            if row["principalFingerprint"] != self.principal
                || row["workspace"] != self.alias
                || row["status"] != status
                || row["id"] != self.id
                || ["taskId", "sessionId"]
                    .iter()
                    .any(|key| row.get(*key).is_some_and(|v| *v != self.id))
            {
                return Err(STALE);
            }
        }
        if task["plan"] != summary["plan"] {
            return Err(STALE);
        }
        // Only Update on a normal, authorized Work may create the first
        // controller. A malformed existing row is never treated as absence.
        let creating = raw.is_none() && self.control == Control::Update;
        let goal = if creating {
            Value::Null
        } else {
            parse(raw.as_deref().ok_or(MISSING)?)?
        };
        if !creating
            && (goal["owner"] != self.principal
                || goal["workId"] != self.id
                || goal["workspace"]
                    .as_str()
                    .is_some_and(|alias| !alias.is_empty() && alias != self.alias))
        {
            return Err(MISSING);
        }
        let link = link
            .as_deref()
            .map(parse)
            .transpose()?
            .unwrap_or(Value::Null);
        tx.commit().map_err(|_| STALE)?;
        Ok(Observation {
            epoch,
            terminal: matches!(status.as_str(), "completed" | "failed" | "cancelled"),
            plan: task["plan"].clone(),
            goal,
            link,
            fence,
            goal_hash,
            initial_objective: if creating {
                task["objective"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .or_else(|| task["title"].as_str())
                    .unwrap_or_default()
                    .to_owned()
            } else {
                String::new()
            },
        })
    }

    // Configuration is chosen here, not by a second host-side Goal handler.
    // Mode changes never grant Resume. First activation, by contrast, must
    // supply a mode and uses the normal Work's objective as its last resort.
    fn update_changes(&self, before: &Observation, now: u64) -> Result<Value, &'static str> {
        let g = &before.goal;
        let creating = g.is_null();
        if creating && self.mode.is_none() {
            return Err("GOAL_UPDATE_MODE");
        }
        if creating && before.terminal {
            return Err("GOAL_UPDATE_TERMINAL");
        }
        let trim = relai_config_domain::config::trim;
        let text = |key: &str| {
            self.update
                .get(key)
                .map(|v| v.as_str().ok_or(INVALID))
                .transpose()
        };
        let requested_objective = text("objective")?;
        let objective = trim(requested_objective.unwrap_or_else(|| {
            if creating {
                &before.initial_objective
            } else {
                g["objective"].as_str().unwrap_or_default()
            }
        }));
        if objective.is_empty() || objective.encode_utf16().count() > 500 {
            return Err("GOAL_UPDATE_OBJECTIVE");
        }
        let mode =
            self.mode
                .as_deref()
                .unwrap_or(if g["mode"] == "loop" { "loop" } else { "goal" });
        let strategy = text("strategy")?.unwrap_or(if creating || g["strategy"] == "adaptive" {
            "adaptive"
        } else {
            "fixed"
        });
        if !matches!(strategy, "fixed" | "adaptive") {
            return Err(INVALID);
        }
        let brief = text("brief")?.unwrap_or_else(|| {
            if creating && mode == "loop" {
                requested_objective.unwrap_or_default()
            } else {
                g["brief"].as_str().unwrap_or_default()
            }
        });
        if brief.encode_utf16().count() > 2000 {
            return Err("GOAL_UPDATE_BRIEF");
        }
        // Keep the stock controller's stricter 12-entry ceiling even where
        // the public schema permits more. Lengths are JavaScript UTF-16 units.
        let criteria = match self.update.get("successCriteria") {
            Some(value) => value.as_array().ok_or(INVALID)?.as_slice(),
            None => g["successCriteria"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default(),
        };
        if criteria.len() > 12 {
            return Err("GOAL_UPDATE_CRITERIA");
        }
        let criteria = criteria
            .iter()
            .map(|item| {
                let text = item.as_str().ok_or("GOAL_UPDATE_CRITERIA")?;
                if trim(text).is_empty() || text.encode_utf16().count() > 500 {
                    return Err("GOAL_UPDATE_CRITERIA");
                }
                Ok(trim(text))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut patch = json!({
            "mode":mode, "strategy":strategy, "successCriteria":criteria, "brief":brief,
            "objective":objective, "objectiveAchieved":false, "nextAttemptAt":0, "updatedAt":now
        });
        let transition = if creating {
            json!({
                "createdAt":now, "resumedAt":now, "conversationId":"", "active":true, "state":"linking",
                "lastCommandId":"", "commandResolutionPending":true, "chatgptProjectName":"", "chatgptProjectId":"",
                "observedNode":"", "stableSince":0, "pendingNode":"", "pendingOutcome":"uncertain",
                "retryCount":0, "error":"", "challenge":null
            })
        } else {
            json!({"commandResolutionPending":false, "lastDecision":null,
                "lastEvidenceFingerprint":"", "helperFailureCount":0, "noProgressCount":0})
        };
        patch
            .as_object_mut()
            .ok_or(STALE)?
            .extend(transition.as_object().ok_or(STALE)?.clone());
        Ok(patch)
    }

    fn resume_changes(&self, before: &Observation, now: u64) -> Result<Value, &'static str> {
        if before.terminal {
            return Err("GOAL_RESUME_TERMINAL");
        }
        let g = &before.goal;
        let original = g["conversationId"].as_str().unwrap_or_default();
        let unresolved = present(&g["pendingNode"])
            && if present(&g["pendingOutcome"]) {
                !matches!(g["pendingOutcome"].as_str(), Some("not_sent" | "accepted"))
            } else {
                // A positive legacy monitoring receipt predates pendingOutcome.
                !(g["state"] == "monitoring" && count(&g["continuationCount"]) > 0)
            };
        if unresolved && !Self::conversation_id(relai_config_domain::config::trim(original)) {
            return Err("GOAL_RESUME_ORIGINAL");
        }
        let mut changes = json!({
            "active":true, "state":"monitoring", "resumedAt":now, "nextAttemptAt":0,
            "error":"", "pauseReason":"", "retryCount":0, "helperFailureCount":0,
            "noProgressCount":0, "objectiveAchieved":false, "updatedAt":now
        });
        if let Some(id) = self.conversation_id.as_deref().filter(|id| *id != original) {
            if g["active"] == true && present(&g["binding"]) {
                return Err("GOAL_RESUME_LINKED");
            }
            if unresolved {
                return Err("GOAL_RESUME_UNSETTLED");
            }
            changes["candidateConversationId"] = json!(if g["active"] == true { id } else { "" });
            changes["candidateSelectedAt"] = json!(now);
            changes["conversationId"] = json!(id);
            changes["binding"] = Value::Null;
            changes["observedNode"] = json!("");
            changes["stableSince"] = json!(0);
            changes["pendingNode"] = json!("");
            changes["pendingPrompt"] = json!("");
            changes["pendingOutcome"] = json!("not_sent");
        } else if g["binding"]["version"] == 1 && g["pauseReason"] == "binding_invalid" {
            // A one-bit merge, not a host-selected binding or an assertion
            // that the original branch has now been verified.
            changes["binding"] = json!({"revalidationRequired":true});
        }
        Ok(changes)
    }

    fn mutate(
        &self,
        db: &mut Connection,
        channel: &mut dyn EffectChannel,
    ) -> Result<Value, &'static str> {
        if self.control == Control::Status {
            return Err(INVALID);
        }
        let mut before = self.observe(db)?;
        for attempt in 0..2 {
            let update = self.control == Control::Update;
            let creating = update && before.goal.is_null();
            if !creating {
                before.public(self)?;
            }
            let revision = count(&before.goal["revision"]);
            let state = if creating {
                ""
            } else {
                before.goal["state"].as_str().ok_or(STALE)?
            };
            let resume = self.control == Control::Resume;
            let next = revision + u64::from(update || resume || state != "stopped");
            if next > MAX_SAFE {
                return Err("GOAL_REVISION_EXHAUSTED");
            }
            // The ordinary writer increments an unchanged finished row, but
            // protects stopped rows except explicit Resume and scope-only Update.
            let changes = if !resume && !update && matches!(state, "finished" | "stopped") {
                json!({})
            } else {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|_| STALE)?
                    .as_millis() as u64;
                if update {
                    self.update_changes(&before, now)?
                } else if resume {
                    let changes = self.resume_changes(&before, now)?;
                    // Validate the projected caller shape, including any
                    // scoped pairing marker, before entering the writer.
                    let mut projected = before.goal.clone();
                    projected
                        .as_object_mut()
                        .ok_or(STALE)?
                        .extend(changes.as_object().ok_or(STALE)?.clone());
                    if changes["binding"].is_object() {
                        projected["binding"] = before.goal["binding"].clone();
                        projected["binding"]["revalidationRequired"] = json!(true);
                    }
                    before.project(self, &projected)?;
                    changes
                } else if self.control == Control::Stop {
                    json!({"active":false, "state":"stopped", "nextAttemptAt":0, "authRequired":false, "updatedAt":now})
                } else {
                    json!({"active":false, "state":"paused", "nextAttemptAt":0, "pauseReason":"user", "updatedAt":now})
                }
            };
            let ack = channel.goal_mutation(json!({
                "epoch":before.epoch, "fence":before.fence, "revision":revision, "changes":changes
            }))?;
            let current = self.observe(db)?;
            if current.epoch != before.epoch
                || current.terminal != before.terminal
                || current.plan != before.plan
                || (current.link != before.link
                    && !(creating && self.connector && before.link.is_null()))
                || (creating
                    && self.connector
                    && (current.link["owner"] != self.principal
                        || current.link["tunnelId"] != current.goal["tunnelId"]
                        || !present(&current.link["linkId"])))
                || (update
                    && !creating
                    && [
                        "active",
                        "state",
                        "binding",
                        "pendingNode",
                        "pendingPrompt",
                        "pendingOutcome",
                        "continuationCount",
                        "iterationCount",
                    ]
                    .iter()
                    .any(|k| match *k {
                        "pendingOutcome"
                            if !present(&before.goal[*k])
                                && present(&before.goal["pendingNode"]) =>
                        {
                            let expected = if before.goal["state"] == "monitoring"
                                && count(&before.goal["continuationCount"]) > 0
                            {
                                "accepted"
                            } else {
                                "uncertain"
                            };
                            current.goal[*k] != expected
                        }
                        "continuationCount" | "iterationCount" => {
                            count(&current.goal[*k]) != count(&before.goal[*k])
                        }
                        _ => current.goal[*k] != before.goal[*k],
                    }))
            {
                return Err(STALE);
            }
            let actual = count(&current.goal["revision"]);
            if !resume
                && !update
                && ack == json!({"newer":actual})
                && attempt == 0
                && actual > revision
            {
                // Only a strictly newer row rejected BEFORE the synchronous
                // updater was entered may be observed again, once, in this turn.
                before = current;
                continue;
            }
            if actual != next
                || ack != json!({"saved":next, "sha256":current.goal_hash})
                || (changes == json!({}) && current.goal["state"] != state)
                || changes.as_object().ok_or(STALE)?.iter().any(|(k, v)| {
                    if resume && k == "binding" && v.is_object() {
                        let mut original = before.goal["binding"].clone();
                        original["revalidationRequired"] = json!(true);
                        current.goal[k] != original
                    } else {
                        current.goal[k] != *v
                    }
                })
            {
                return Err(STALE);
            }
            let goal = current.public(self)?;
            return self.finish(db, current, goal);
        }
        Err(STALE)
    }

    fn read(&self, db: &mut Connection) -> Result<Value, &'static str> {
        let before = self.observe(db)?;
        let goal = before.public(self)?;
        self.finish(db, before, goal)
    }

    fn finish(
        &self,
        db: &mut Connection,
        before: Observation,
        goal: Value,
    ) -> Result<Value, &'static str> {
        if self.observe(db)? != before {
            return Err(STALE);
        }
        Ok(json!({"ok":true,"historyRevision":before.epoch,"goal":goal}))
    }
}

fn present(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.0),
        _ => true,
    }
}

fn count(v: &Value) -> u64 {
    let n = v
        .as_f64()
        .or_else(|| v.as_str()?.trim().parse().ok())
        .unwrap_or_default();
    if n.fract() == 0.0 && (0.0..=MAX_SAFE as f64).contains(&n) {
        n as u64
    } else {
        0
    }
}

fn finished_plan(plan: &Value) -> bool {
    plan["steps"].as_array().is_some_and(|steps| {
        steps.iter().any(|s| s["status"] == "completed")
            && steps
                .iter()
                .all(|s| s["status"] == "completed" || s["status"] == "skipped")
    })
}

impl Observation {
    fn public(&self, request: &Status) -> Result<Value, &'static str> {
        self.project(request, &self.goal)
    }

    fn project(&self, request: &Status, g: &Value) -> Result<Value, &'static str> {
        let active = g["active"].as_bool().ok_or(STALE)?;
        let state = g["state"].as_str().ok_or(STALE)?;
        let pause = g["pauseReason"].as_str().unwrap_or_default();
        let mode = if g["mode"] == "loop" { "loop" } else { "goal" };
        if request.control != Control::Update && request.mode.as_ref().is_some_and(|m| m != mode) {
            return Err("GOAL_MODE_MISMATCH");
        }
        let adaptive = g["strategy"] == "adaptive";
        let tunnel = g["tunnelId"].as_str().unwrap_or_default();
        let link = &self.link;
        let scoped_link = link["owner"] == g["owner"] && link["tunnelId"] == tunnel;
        let binding = &g["binding"];
        // Old bindings may omit version/verifiedAt. Never echo an object from a
        // malformed record into a public identifier or link receipt.
        if !g["conversationId"].is_null() && !g["conversationId"].is_string()
            || !binding.is_null() && !binding.is_object()
            || binding
                .get("version")
                .is_some_and(|v| !matches!(v.as_u64(), Some(0 | 1)))
        {
            return Err(STALE);
        }
        let mismatch = binding["version"] == 1
            && !(present(&binding["conversationId"])
                && binding["conversationId"] == g["conversationId"]
                && binding["owner"] == g["owner"]
                && binding["tunnelId"] == tunnel
                && binding["messageId"]
                    .as_str()
                    .is_some_and(|id| !id.is_empty())
                && binding["receiptMessageId"]
                    .as_str()
                    .is_some_and(|id| !id.is_empty())
                && binding["verifiedAt"].is_number()
                && count(&binding["verifiedAt"]) > 0
                && scoped_link
                && present(&link["linkId"]));
        let revalidate = binding["revalidationRequired"] == true;
        let rechecking = active && revalidate && !mismatch;
        let invalid =
            mismatch || revalidate || matches!(pause, "binding_invalid" | "missing_original_chat");
        let linked = !invalid && present(binding);
        let readiness = if rechecking && state == "monitoring" {
            "linking"
        } else if invalid && active && !rechecking {
            "needs_user"
        } else if active && linked && state == "monitoring" {
            "ready"
        } else {
            state
        };
        let chat_state = if state == "needs_user" && pause == "binding_ambiguous" {
            "conflicting_matches"
        } else if invalid && !rechecking {
            "needs_attention"
        } else if linked {
            "linked"
        } else if present(&g["authRequired"]) || state == "needs_auth" {
            "waiting_for_account"
        } else if state == "rate_limited" {
            "rate_limited"
        } else if active {
            "finding_chat"
        } else if matches!(
            state,
            "stopped" | "finished" | "cancelled" | "completed_unverified"
        ) || (state == "paused" && pause == "user")
        {
            "inactive"
        } else {
            "needs_attention"
        };
        let mut chat = json!({"state":chat_state});
        if state == "rate_limited" {
            chat["rateLimitReason"] = if present(&g["rateLimitReason"]) {
                g["rateLimitReason"].clone()
            } else {
                json!("upstream")
            };
        }
        if linked {
            if binding
                .get("verifiedAt")
                .is_some_and(|v| v.as_u64().is_none_or(|n| !(1..=MAX_SAFE).contains(&n)))
            {
                return Err(STALE);
            }
            for k in ["version", "verifiedAt"] {
                if let Some(value) = binding.get(k) {
                    chat[k] = value.clone();
                }
            }
            chat["conversationUrl"] = json!(format!(
                "https://chatgpt.com/c/{}",
                binding["conversationId"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .ok_or(STALE)?
            ));
        }
        let mut out = json!({
            "ok":true, "work_id":request.id, "goalActive":active,
            "modeAcknowledgement":{"requested":mode,"effective":mode,"readiness":readiness},
            "state":state, "mode":mode, "strategy":if adaptive {"adaptive"} else {"fixed"},
            "objective":g["objective"].as_str().unwrap_or_default(),
            "successCriteria":g["successCriteria"].as_array().map(Vec::as_slice).unwrap_or_default(),
            "brief":g["brief"].as_str().unwrap_or_default(),
            "objectiveAchieved":g["objectiveAchieved"] == true,
            "evaluatorState":if present(&g["evaluatorState"]) {g["evaluatorState"].clone()}
                else if adaptive {json!("pending")} else {json!("fixed")},
            "lastDecision":if present(&g["lastDecision"]) {&g["lastDecision"]} else {&Value::Null},
            "conversationId":if present(&g["conversationId"]) {&g["conversationId"]} else {&Value::Null},
            "chatLink":chat, "maxRetries":5,
        });
        for k in [
            "revision",
            "continuationCount",
            "iterationCount",
            "helperFailureCount",
            "noProgressCount",
            "retryCount",
        ] {
            out[k] = json!(count(&g[k]));
        }
        for k in ["tunnelId", "error", "nextAttemptAt", "challenge"] {
            if present(&g[k]) {
                out[k] = g[k].clone();
            }
        }
        if present(&g["authRequired"]) {
            out["authRequired"] = json!(true);
        }
        if matches!(request.control, Control::Stop | Control::Pause) {
            return Ok(out);
        }
        if request.connector && active && !present(binding) && scoped_link {
            let marker = |s: &str| {
                s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
            };
            let link_id = link["linkId"].as_str().unwrap_or_default();
            if !marker(&request.id)
                || request.id.len() > 128
                || !marker(link_id)
                || link_id.len() != 32
            {
                return Err("INVALID_GOAL_PAIRING");
            }
            out["pairingMarker"] = json!(format!("Rel.AI Goal pairing: {}:{link_id}", request.id));
            out["nextAction"] = json!(
                "Include pairingMarker exactly once as a plain-text line in your next normal reply to this chat. No file read or materialization is needed. Chat linking is not ready until verified."
            );
        } else if request.control == Control::Status
            && (state != "needs_user" || pause != "connection_unavailable")
        {
            if mode == "loop" && !self.terminal && finished_plan(&self.plan) {
                out["nextAction"] = json!(
                    "The iteration plan is complete, but this Loop task is still open. If its objective is verified, call relai_work action \"complete\" with this work_id and a factual summary; otherwise plan the next necessary iteration."
                );
            } else if mode == "goal"
                && g["objectiveAchieved"] == true
                && state == "needs_finalization"
            {
                out["nextAction"] = json!(
                    "Achievement evidence is accepted. Call relai_work action \"complete\" with this work_id and a factual summary."
                );
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    const OTHER: &str = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBA";
    const LINK: &str = "0123456789ABCDEF0123456789ABCDEF";

    fn fixture(alias: &str) -> (Connection, Status) {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE state_meta(key TEXT PRIMARY KEY,value TEXT);
             INSERT INTO state_meta VALUES ('schema_version','2'),('extension_schema_version','6'),
                ('task_history_legacy_migrated_v1','1'),('task_history_clear_revision_v1','0'),
                ('task_history_read_settlement_v1','1');
             CREATE TABLE task_history(id TEXT PRIMARY KEY,updated_at_ms INTEGER,payload TEXT);
             CREATE TABLE task_history_summaries(id TEXT PRIMARY KEY,workspace TEXT,status TEXT,updated_at_ms INTEGER,payload TEXT);"
        ).unwrap();
        let task=json!({"version":3,"id":"w","sessionId":"w","taskId":"w","principalFingerprint":OWNER,
            "workspace":alias,"status":"running","plan":{"steps":[{"status":"completed"},{"status":"skipped"}]}}).to_string();
        db.execute("INSERT INTO task_history VALUES ('w',4,?1)", [&task])
            .unwrap();
        db.execute(
            "INSERT INTO task_history_summaries VALUES ('w',?1,'running',4,?2)",
            (alias, &task),
        )
        .unwrap();
        let goal = json!({"workId":"w","workspace":alias,"owner":OWNER,"active":false,
            "state":"stopped","mode":"goal","strategy":"fixed","objective":"fixture",
            "revision":3,"continuationCount":"2","pendingPrompt":"private","lease":{"token":"private"}});
        let link = json!({"owner":OWNER,"tunnelId":"","linkId":LINK});
        db.execute(
            "INSERT INTO state_meta VALUES ('chatgpt_goal:w',?1),('chatgpt_goal_link:w',?2)",
            (goal.to_string(), link.to_string()),
        )
        .unwrap();
        let status = Status::parse(
            json!({"workspace":alias,"action":"goal_status","work_id":"w"})
                .as_object()
                .unwrap(),
            OWNER,
            &BTreeSet::from(["project".into()]),
            false,
        )
        .unwrap();
        (db, status)
    }

    struct Host<F>(F);
    impl<F: FnMut(Value) -> Result<Value, &'static str>> EffectChannel for Host<F> {
        fn started(&mut self) -> Result<(), &'static str> {
            Ok(())
        }
        fn goal_mutation(&mut self, intent: Value) -> Result<Value, &'static str> {
            (self.0)(intent)
        }
    }

    fn mutation_fixture(state: &str) -> (tempfile::TempDir, Connection, Connection, Status) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fixture.sqlite");
        let (db, mut req) = fixture("project");
        db.execute(
            "UPDATE state_meta SET value=json_set(value, '$.state', ?1, '$.mode', 'loop')
            WHERE key='chatgpt_goal:w'",
            [state],
        )
        .unwrap();
        db.execute("VACUUM INTO ?1", [path.to_str().unwrap()])
            .unwrap();
        req.control = Control::Pause;
        req.connector = true;
        let reader = Connection::open(&path).unwrap();
        reader.execute_batch("PRAGMA query_only=ON").unwrap();
        (dir, reader, Connection::open(path).unwrap(), req)
    }

    #[test]
    fn update_first_activation_is_atomic_and_only_connector_pairing_is_disclosed() {
        for connector in [true, false] {
            let (_dir, mut reader, mut writer, mut req) = mutation_fixture("stopped");
            writer
                .execute_batch(
                    "DELETE FROM state_meta WHERE key IN ('chatgpt_goal:w','chatgpt_goal_link:w');
                 UPDATE task_history SET payload=json_set(payload,'$.title','  Work title  ');",
                )
                .unwrap();
            req.control = Control::Update;
            req.connector = connector;
            let no_writer = |_: Value| panic!("missing mode must not invoke writer");
            assert_eq!(
                req.mutate(&mut reader, &mut Host(no_writer)),
                Err("GOAL_UPDATE_MODE")
            );
            req.mode = Some("loop".into());
            req.update
                .insert("successCriteria".into(), json!(["  checked  "]));
            let mut writes = 0;
            let result = req
                .mutate(
                    &mut reader,
                    &mut Host(|intent: Value| {
                        writes += 1;
                        let before = req.observe(&mut writer).unwrap();
                        assert!(before.goal.is_null());
                        assert_eq!(intent["fence"], before.fence);
                        assert_eq!(intent["revision"], 0);
                        let mut row = intent["changes"].clone();
                        assert_eq!(row.as_object().unwrap().len(), 24);
                        assert_eq!(row["strategy"], "adaptive");
                        assert_eq!(row["objective"], "Work title");
                        assert_eq!(row["brief"], "");
                        assert_eq!(row["successCriteria"], json!(["checked"]));
                        assert_eq!(row["commandResolutionPending"], true);
                        row["revision"] = json!(1);
                        row["workId"] = json!("w");
                        row["owner"] = json!(OWNER);
                        row["workspace"] = json!("project");
                        row["tunnelId"] = json!("");
                        writer
                            .execute(
                                "INSERT INTO state_meta VALUES ('chatgpt_goal:w',?1)",
                                [row.to_string()],
                            )
                            .unwrap();
                        if connector {
                            writer
                                .execute(
                                    "INSERT INTO state_meta VALUES ('chatgpt_goal_link:w',?1)",
                                    [json!({"owner":OWNER,"tunnelId":"","linkId":LINK})
                                        .to_string()],
                                )
                                .unwrap();
                        }
                        Ok(json!({"saved":1,"sha256":req.observe(&mut writer).unwrap().goal_hash}))
                    }),
                )
                .unwrap();
            assert_eq!(writes, 1);
            let goal = &result["goal"];
            assert_eq!(goal["revision"], 1);
            assert_eq!(goal["state"], "linking");
            assert_eq!(goal["goalActive"], true);
            assert_eq!(goal["pairingMarker"].is_string(), connector);
            assert!(!result.to_string().contains(OWNER));
        }
    }

    #[test]
    fn update_changes_scope_not_lifecycle_and_never_retries_a_lost_write() {
        for race in [false, true] {
            let (_dir, mut reader, mut writer, mut req) = mutation_fixture("stopped");
            req.control = Control::Update;
            req.mode = Some("goal".into());
            req.update.insert("objective".into(), json!(" edit scope "));
            let mut attempts = 0;
            let result = req.mutate(
                &mut reader,
                &mut Host(|intent: Value| {
                    attempts += 1;
                    let mut row = req.observe(&mut writer).unwrap().goal;
                    let changes = intent["changes"].as_object().unwrap();
                    assert_eq!(changes.len(), 13);
                    assert_eq!(changes["mode"], "goal");
                    assert_eq!(changes["objective"], "edit scope");
                    assert!(!changes.contains_key("state") && !changes.contains_key("active"));
                    if !race {
                        row.as_object_mut().unwrap().extend(changes.clone());
                    }
                    row["revision"] = json!(4);
                    writer
                        .execute(
                            "UPDATE state_meta SET value=?1 WHERE key='chatgpt_goal:w'",
                            [row.to_string()],
                        )
                        .unwrap();
                    if race {
                        return Ok(json!({"newer":4}));
                    }
                    Ok(json!({"saved":4,"sha256":req.observe(&mut writer).unwrap().goal_hash}))
                }),
            );
            assert_eq!(attempts, 1);
            if race {
                assert_eq!(result, Err(STALE));
                continue;
            }
            let body = result.unwrap();
            assert_eq!(body["goal"]["state"], "stopped");
            assert_eq!(body["goal"]["goalActive"], false);
            assert_eq!(body["goal"]["continuationCount"], 2);
            assert_eq!(body["goal"]["mode"], "goal");
            assert!(!body.to_string().contains("private"));
        }
    }

    #[test]
    fn update_checks_controller_limits_in_utf16_before_entering_the_writer() {
        let (_dir, mut reader, _, mut req) = mutation_fixture("stopped");
        req.control = Control::Update;
        let mut before = req.observe(&mut reader).unwrap();
        for (field, value, code) in [
            (
                "objective",
                json!("😀".repeat(251)),
                "GOAL_UPDATE_OBJECTIVE",
            ),
            ("brief", json!("😀".repeat(1001)), "GOAL_UPDATE_BRIEF"),
            (
                "successCriteria",
                json!(vec!["test"; 13]),
                "GOAL_UPDATE_CRITERIA",
            ),
            ("successCriteria", json!([" "]), "GOAL_UPDATE_CRITERIA"),
        ] {
            req.update.clear();
            req.update.insert(field.into(), value);
            assert_eq!(req.update_changes(&before, 10), Err(code));
        }
        req.update.clear();
        req.update
            .insert("objective".into(), json!("😀".repeat(250)));
        req.update.insert("brief".into(), json!("😀".repeat(1000)));
        req.update
            .insert("successCriteria".into(), json!(vec!["x".repeat(500); 12]));
        assert!(req.update_changes(&before, 10).is_ok());
        before.terminal = true;
        before.goal = Value::Null;
        req.mode = Some("goal".into());
        assert_eq!(req.update_changes(&before, 10), Err("GOAL_UPDATE_TERMINAL"));
    }

    #[test]
    fn pause_is_owned_and_projected_without_a_second_public_status_call() {
        for state in ["monitoring", "paused", "finished", "stopped"] {
            let (_dir, mut reader, mut writer, req) = mutation_fixture(state);
            let mut writes = 0;
            let result = req
                .mutate(
                    &mut reader,
                    &mut Host(|intent: Value| {
                        writes += 1;
                        let before = req.observe(&mut writer).unwrap();
                        assert_eq!(intent["fence"], before.fence);
                        assert_eq!(intent["epoch"], "0");
                        assert_eq!(intent["revision"], 3);
                        let mut row = before.goal;
                        let changes = intent["changes"].as_object().unwrap();
                        if matches!(state, "finished" | "stopped") {
                            assert!(changes.is_empty());
                        } else {
                            assert_eq!(changes.len(), 5);
                            assert_eq!(changes["active"], false);
                            assert_eq!(changes["state"], "paused");
                            assert_eq!(changes["nextAttemptAt"], 0);
                            assert_eq!(changes["pauseReason"], "user");
                            assert!(changes["updatedAt"].as_u64().is_some_and(|t| t > 0));
                            row.as_object_mut().unwrap().extend(changes.clone());
                        }
                        if state != "stopped" {
                            row["revision"] = json!(4);
                            writer
                                .execute(
                                    "UPDATE state_meta SET value=?1 WHERE key='chatgpt_goal:w'",
                                    [row.to_string()],
                                )
                                .unwrap();
                        }
                        let saved = req.observe(&mut writer).unwrap();
                        Ok(json!({"saved":saved.goal["revision"],"sha256":saved.goal_hash}))
                    }),
                )
                .unwrap();
            assert_eq!(writes, 1);
            assert_eq!(
                result["goal"]["revision"],
                if state == "stopped" { 3 } else { 4 }
            );
            assert_eq!(
                result["goal"]["state"],
                if matches!(state, "finished" | "stopped") {
                    state
                } else {
                    "paused"
                }
            );
            for key in [
                "pairingMarker",
                "nextAction",
                "pendingPrompt",
                "owner",
                "lease",
                "fence",
            ] {
                assert!(result["goal"].get(key).is_none());
            }
        }
    }

    #[test]
    fn stop_clears_auth_and_retries_but_keeps_unsettled_send_and_spent_work() {
        let (_dir, mut reader, mut writer, _) = mutation_fixture("needs_auth");
        let req = Status::parse(
            json!({"workspace":"project","action":"goal_stop","work_id":"w","mode":"loop"})
                .as_object()
                .unwrap(),
            OWNER,
            &BTreeSet::from(["project".into()]),
            true,
        )
        .unwrap();
        writer
            .execute(
                "UPDATE state_meta SET value=json_set(value, '$.authRequired', json('true'),
            '$.nextAttemptAt', 42, '$.pendingNode', 'x', '$.pendingOutcome', 'uncertain',
            '$.pauseReason', 'preserve', '$.iterationCount', 7) WHERE key='chatgpt_goal:w'",
                [],
            )
            .unwrap();
        for repeated in [false, true] {
            let mut calls = 0;
            let stopped = req
                .mutate(
                    &mut reader,
                    &mut Host(|intent: Value| {
                        calls += 1;
                        let before = req.observe(&mut writer).unwrap();
                        assert_eq!(intent["fence"], before.fence);
                        let patch = &intent["changes"];
                        if repeated {
                            assert_eq!(patch, &json!({}));
                        } else {
                            let now = patch["updatedAt"].as_u64().unwrap();
                            assert!(now > 0);
                            assert_eq!(
                                patch,
                                &json!({"active":false,"state":"stopped","authRequired":false,
                        "nextAttemptAt":0,"updatedAt":now})
                            );
                            let mut row = before.goal;
                            row.as_object_mut()
                                .unwrap()
                                .extend(patch.as_object().unwrap().clone());
                            row["revision"] = json!(4);
                            writer
                                .execute(
                                    "UPDATE state_meta SET value=?1 WHERE key='chatgpt_goal:w'",
                                    [row.to_string()],
                                )
                                .unwrap();
                        }
                        let saved = req.observe(&mut writer).unwrap();
                        Ok(json!({"saved":saved.goal["revision"],"sha256":saved.goal_hash}))
                    }),
                )
                .unwrap();
            assert_eq!(calls, 1);
            let goal = &stopped["goal"];
            assert_eq!(goal["revision"], 4);
            assert_eq!(goal["state"], "stopped");
            assert_eq!(goal["goalActive"], false);
            for k in [
                "authRequired",
                "nextAttemptAt",
                "pendingNode",
                "pendingPrompt",
                "pairingMarker",
                "nextAction",
            ] {
                assert!(goal.get(k).is_none());
            }
            let row = req.observe(&mut reader).unwrap().goal;
            assert_eq!(row["pendingNode"], "x");
            assert_eq!(row["pendingOutcome"], "uncertain");
            assert_eq!(row["pauseReason"], "preserve");
            assert_eq!(row["continuationCount"], "2");
            assert_eq!(row["iterationCount"], 7);
        }
    }

    const CHAT_A: &str = "00000000-0000-4000-8000-000000000001";
    const CHAT_B: &str = "00000000-0000-4000-8000-000000000002";

    #[test]
    fn resume_cannot_borrow_stop_authority_switch_live_chats_or_forget_uncertain_sends() {
        let (_dir, mut reader, _, mut req) = mutation_fixture("paused");
        let mut before = req.observe(&mut reader).unwrap();
        req.control = Control::Resume;
        req.conversation_id = Some(CHAT_B.into());
        before.goal["pendingNode"] = json!("sent");
        assert_eq!(req.resume_changes(&before, 50), Err("GOAL_RESUME_ORIGINAL"));
        before.goal["conversationId"] = json!(CHAT_A);
        assert_eq!(
            req.resume_changes(&before, 50),
            Err("GOAL_RESUME_UNSETTLED")
        );
        before.goal["pendingOutcome"] = json!("accepted");
        let patch = req.resume_changes(&before, 50).unwrap();
        assert_eq!(patch["candidateConversationId"], "");
        assert_eq!(patch["conversationId"], CHAT_B);
        assert_eq!(patch["pendingOutcome"], "not_sent");
        assert_eq!(patch["binding"], Value::Null);
        before.goal["active"] = json!(true);
        assert_eq!(
            req.resume_changes(&before, 50).unwrap()["candidateConversationId"],
            CHAT_B
        );
        before.goal["binding"] = json!({"version":1,"messageId":"preserve"});
        assert_eq!(req.resume_changes(&before, 50), Err("GOAL_RESUME_LINKED"));
        before.goal["pauseReason"] = json!("binding_invalid");
        req.conversation_id = Some(CHAT_A.into());
        let patch = req.resume_changes(&before, 50).unwrap();
        assert_eq!(patch["binding"], json!({"revalidationRequired":true}));
        for key in [
            "pendingNode",
            "pendingPrompt",
            "pendingOutcome",
            "continuationCount",
            "iterationCount",
            "owner",
        ] {
            assert!(patch.get(key).is_none());
        }
        before.terminal = true;
        assert_eq!(req.resume_changes(&before, 50), Err("GOAL_RESUME_TERMINAL"));
        for (action, id) in [("goal_resume", "not-a-uuid"), ("goal_stop", CHAT_A)] {
            assert!(Status::parse(
                json!({"action":action,"workspace":"project","conversationId":id,"work_id":"w"})
                    .as_object().unwrap(),
                OWNER, &BTreeSet::from(["project".into()]), false).is_err());
        }
    }

    #[test]
    fn resume_reactivates_stopped_once_and_rejects_concurrent_stop_without_retry() {
        for conflict in [true, false] {
            let (_dir, mut reader, mut writer, mut req) = mutation_fixture("stopped");
            req.control = Control::Resume;
            let mut calls = 0;
            let result = req.mutate(
                &mut reader,
                &mut Host(|intent: Value| {
                    calls += 1;
                    let before = req.observe(&mut writer).unwrap();
                    assert_eq!(intent["fence"], before.fence);
                    let mut row = before.goal;
                    if !conflict {
                        row.as_object_mut()
                            .unwrap()
                            .extend(intent["changes"].as_object().unwrap().clone());
                    }
                    row["revision"] = json!(4);
                    writer
                        .execute(
                            "UPDATE state_meta SET value=?1 WHERE key='chatgpt_goal:w'",
                            [row.to_string()],
                        )
                        .unwrap();
                    if conflict {
                        return Ok(json!({"newer":4}));
                    }
                    let saved = req.observe(&mut writer).unwrap();
                    Ok(json!({"saved":4,"sha256":saved.goal_hash}))
                }),
            );
            assert_eq!(calls, 1);
            if conflict {
                assert_eq!(result, Err(STALE));
                assert_eq!(req.observe(&mut reader).unwrap().goal["state"], "stopped");
            } else {
                let goal = &result.unwrap()["goal"];
                assert_eq!(goal["revision"], 4);
                assert_eq!(goal["state"], "monitoring");
                assert_eq!(goal["goalActive"], true);
                assert_eq!(goal["continuationCount"], 2);
                assert!(goal.get("pairingMarker").is_some());
                assert!(goal.get("pendingPrompt").is_none());
            }
        }
    }

    #[test]
    fn pause_reobserves_one_strict_pre_write_conflict_only() {
        for error in [
            "drift",
            "same",
            "unknown",
            "epoch",
            "wrong_owner",
            "missing_ack",
        ] {
            let (_dir, mut reader, writer, req) = mutation_fixture("monitoring");
            let mut calls = 0;
            let result = req.mutate(&mut reader, &mut Host(|_: Value| {
                calls += 1;
                match error {
                    "same" => return Ok(json!({"newer":3})),
                    "unknown" => return Err("GOAL_PAUSE_OUTCOME_UNKNOWN"),
                    "missing_ack" => return Ok(json!({"saved":3})),
                    "epoch" => { writer.execute("UPDATE state_meta SET value='2' WHERE key='task_history_clear_revision_v1'", []).unwrap(); }
                    "wrong_owner" => { writer.execute("UPDATE state_meta SET value=json_set(value,'$.owner',?1) WHERE key='chatgpt_goal:w'", [OTHER]).unwrap(); }
                    _ => {}
                }
                writer.execute("UPDATE state_meta SET value=json_set(value,'$.revision',?1) WHERE key='chatgpt_goal:w'", [3 + calls]).unwrap();
                Ok(json!({"newer":3+calls}))
            }));
            assert!(result.is_err());
            assert_eq!(calls, if error == "drift" { 2 } else { 1 });
        }
    }

    #[test]
    fn pause_refuses_unadmitted_mutation_before_effect() {
        let (_dir, mut reader, writer, mut req) = mutation_fixture("monitoring");
        let mut no_write =
            Host(|_: Value| -> Result<Value, &'static str> { panic!("unadmitted writer") });
        req.mode = Some("goal".into());
        assert_eq!(
            req.mutate(&mut reader, &mut no_write),
            Err("GOAL_MODE_MISMATCH")
        );
        req.mode = None;
        writer
            .execute(
                "INSERT INTO state_meta VALUES ('task_history_read_pending_v1:w','[]')",
                [],
            )
            .unwrap();
        assert_eq!(req.mutate(&mut reader, &mut no_write), Err(STALE));
        assert!(
            Status::parse(
                json!({"action":"goal_pause","work_id":"w","workspace":"project","revision":3})
                    .as_object()
                    .unwrap(),
                OWNER,
                &BTreeSet::from(["project".into()]),
                true
            )
            .is_err()
        );
    }

    #[test]
    fn stopped_projectless_and_bound_keep_only_public_fields() {
        for alias in ["", "project"] {
            let (mut db, mut req) = fixture(alias);
            db.execute_batch("PRAGMA query_only=ON").unwrap();
            let result = req.read(&mut db).unwrap();
            assert_eq!(
                result,
                json!({"ok":true,"historyRevision":"0","goal":{
                "ok":true,"work_id":"w","goalActive":false,"state":"stopped",
                "modeAcknowledgement":{"requested":"goal","effective":"goal","readiness":"stopped"},
                "mode":"goal","strategy":"fixed","objective":"fixture","brief":"","successCriteria":[],
                "revision":3,"objectiveAchieved":false,"evaluatorState":"fixed","lastDecision":null,
                "iterationCount":0,"noProgressCount":0,"helperFailureCount":0,
                "conversationId":null,"chatLink":{"state":"inactive"},"continuationCount":2,
                "retryCount":0,"maxRetries":5}})
            );
            req.mode = Some("loop".into());
            assert_eq!(req.read(&mut db), Err("GOAL_MODE_MISMATCH"));
            req.principal = OTHER.into();
            assert_eq!(req.read(&mut db), Err(STALE));
        }
    }

    #[test]
    fn legacy_binding_is_bounded_and_malformed_fields_do_not_escape() {
        let (mut db, req) = fixture("");
        let mut view = req.observe(&mut db).unwrap();
        view.goal["conversationId"] = json!("fixture");
        view.goal["binding"] = json!({"version":0, "conversationId":"fixture", "owner":OWNER,
            "messageId":"old", "receiptMessageId":"receipt", "ignored":"private"});
        assert_eq!(
            view.public(&req).unwrap()["chatLink"],
            json!({"state":"linked",
            "version":0, "conversationUrl":"https://chatgpt.com/c/fixture"})
        );
        view.goal["binding"]
            .as_object_mut()
            .unwrap()
            .remove("version");
        view.goal["binding"]["verifiedAt"] = json!(42);
        assert_eq!(
            view.public(&req).unwrap()["chatLink"],
            json!({"state":"linked",
            "verifiedAt":42, "conversationUrl":"https://chatgpt.com/c/fixture"})
        );
        let original = view.goal.clone();
        for key in ["version", "verifiedAt", "conversationId"] {
            view.goal["binding"][key] = json!({"private":"never"});
            assert_eq!(view.public(&req), Err(STALE));
            view.goal = original.clone();
        }
        view.goal["binding"] = json!("broken");
        assert_eq!(view.public(&req), Err(STALE));
        view.goal = original;
        view.goal["conversationId"] = json!(["private"]);
        assert_eq!(view.public(&req), Err(STALE));
    }

    #[test]
    fn link_scope_revalidation_pairing_and_ceiling() {
        let (mut db, mut req) = fixture("project");
        let mut view = req.observe(&mut db).unwrap();
        view.goal["active"] = json!(true);
        view.goal["state"] = json!("monitoring");
        assert!(view.public(&req).unwrap().get("pairingMarker").is_none());
        req.connector = true;
        assert_eq!(
            view.public(&req).unwrap()["pairingMarker"],
            format!("Rel.AI Goal pairing: w:{LINK}")
        );
        view.goal["conversationId"] = json!("fixture");
        view.goal["binding"] = json!({"version":1,"conversationId":"fixture","owner":OWNER,
            "tunnelId":"","messageId":"a","receiptMessageId":"b","verifiedAt":1});
        let linked = view.public(&req).unwrap();
        assert_eq!(linked["modeAcknowledgement"]["readiness"], "ready");
        assert_eq!(
            linked["chatLink"],
            json!({"state":"linked","version":1,"verifiedAt":1,
            "conversationUrl":"https://chatgpt.com/c/fixture"})
        );
        assert!(linked.get("pairingMarker").is_none());
        view.goal["binding"]["revalidationRequired"] = json!(true);
        assert_eq!(
            view.public(&req).unwrap()["modeAcknowledgement"]["readiness"],
            "linking"
        );
        view.link["owner"] = json!(OTHER);
        let denied = view.public(&req).unwrap();
        assert_eq!(denied["modeAcknowledgement"]["readiness"], "needs_user");
        assert_eq!(denied["chatLink"], json!({"state":"needs_attention"}));
        view.goal["binding"] = Value::Null;
        assert!(view.public(&req).unwrap().get("pairingMarker").is_none());
        view.link["owner"] = json!(OWNER);
        view.link["linkId"] = json!("wrong");
        assert_eq!(view.public(&req), Err("INVALID_GOAL_PAIRING"));
    }

    #[test]
    fn loop_completion_terminal_blocked_and_finalization_hints() {
        let (mut db, req) = fixture("");
        let mut view = req.observe(&mut db).unwrap();
        view.goal["mode"] = json!("loop");
        view.goal["active"] = json!(true);
        view.goal["state"] = json!("rate_limited");
        let iteration = view.public(&req).unwrap();
        assert_eq!(
            iteration["chatLink"],
            json!({"state":"rate_limited","rateLimitReason":"upstream"})
        );
        assert!(
            iteration["nextAction"]
                .as_str()
                .unwrap()
                .contains("Loop task is still open")
        );
        view.terminal = true;
        assert!(view.public(&req).unwrap().get("nextAction").is_none());
        view.terminal = false;
        view.plan["steps"][1]["status"] = json!("blocked");
        assert!(view.public(&req).unwrap().get("nextAction").is_none());
        view.goal["mode"] = json!("goal");
        view.goal["objectiveAchieved"] = json!(true);
        view.goal["state"] = json!("needs_finalization");
        assert!(
            view.public(&req).unwrap()["nextAction"]
                .as_str()
                .unwrap()
                .contains("Achievement evidence")
        );
    }

    #[test]
    fn stale_epoch_pending_or_changed_goal_refuses_before_disclosure() {
        for sql in [
            "UPDATE state_meta SET value='1' WHERE key='task_history_clear_revision_v1'",
            "INSERT INTO state_meta VALUES ('task_history_read_pending_v1:w','[]')",
            "UPDATE state_meta SET value=json_set(value,'$.revision',4) WHERE key='chatgpt_goal:w'",
            "DELETE FROM state_meta WHERE key='chatgpt_goal_link:w'",
            "UPDATE task_history_summaries SET workspace='foreign'",
        ] {
            let (mut db, req) = fixture("project");
            let before = req.observe(&mut db).unwrap();
            let result = before.public(&req).unwrap();
            db.execute_batch(sql).unwrap();
            assert_eq!(req.finish(&mut db, before, result), Err(STALE));
        }
        let (mut db, req) = fixture("");
        db.execute(
            "UPDATE state_meta SET value=json_set(value,'$.owner',?1) WHERE key='chatgpt_goal:w'",
            [OTHER],
        )
        .unwrap();
        assert_eq!(req.read(&mut db), Err(MISSING));
        assert!(
            Status::parse(
                json!({"workspace":"other","action":"goal_status","work_id":"w"})
                    .as_object()
                    .unwrap(),
                OWNER,
                &BTreeSet::new(),
                true
            )
            .is_err()
        );
    }
}
