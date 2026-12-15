//! Installed Work Plan. The ordinary Work queue/authentication, write fence,
//! display sanitizer and synchronous journal publication stay with the live
//! host. This owner decides the complete ordered replacement and whether the
//! existing fixed Goal may be closed. A child never holds write capability.
use crate::{
    installed_action_protocol::{
        ActionResult, InstalledAction, InstalledPreparedAction, InstalledPreparedScope, WorkPhase,
    },
    live_read::LiveReadProfile,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

const INVALID: &str = "INVALID_TOOL_ARGUMENTS";
const DENIED: &str = "AUTHORIZATION_DENIED";
const MAX_SAFE: u64 = (1u64 << 53) - 1;

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

// Shared JS display limits and the Goal summary cutoff count UTF-16 units,
// including a possible lone surrogate. Keep units lossless across the pipe.
#[derive(Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Step {
    id: Vec<u16>,
    title: Vec<u16>,
    detail: Vec<u16>,
    status: String,
}

impl Step {
    // Begin and explicit Plan retain original slot numbers when filtering empty titles.
    pub(crate) fn ordered(steps: Vec<Self>) -> Vec<Self> {
        let mut candidate = Vec::with_capacity(steps.len());
        for (index, mut step) in steps.into_iter().enumerate() {
            if step.title.is_empty() {
                continue;
            }
            if step.id.is_empty() {
                step.id = utf16(&format!("step-{}", index + 1));
            }
            candidate.push(step);
        }
        candidate
    }

    pub(crate) fn initial(title: Vec<u16>, detail: Vec<u16>) -> Self {
        Self {
            id: utf16("goal"),
            title,
            detail,
            status: "in_progress".to_owned(),
        }
    }

    pub(crate) fn valid(&self) -> bool {
        self.id.len() <= 80
            && self.title.len() <= 300
            && self.detail.len() <= 500
            && matches!(
                self.status.as_str(),
                "pending" | "in_progress" | "completed" | "skipped" | "blocked"
            )
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    revision: u64,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Task {
    id: String,
    workspace: String,
    owner: String,
    active_calls: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Goal {
    active: bool,
    mode: String,
    strategy: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanTurn {
    action: String,
    workspace: String,
    work_id: String,
    task: Task,
    goal: Option<Goal>,
    current: Plan,
    steps: Vec<Step>,
}

impl PlanTurn {
    fn parse(
        args: Map<String, Value>,
        principal: &str,
        aliases: &BTreeSet<String>,
    ) -> Result<Self, &'static str> {
        let turn: Self = serde_json::from_value(Value::Object(args)).map_err(|_| INVALID)?;
        if turn.action != "plan"
            || turn.work_id.is_empty()
            || turn.work_id.encode_utf16().count() > 200
            || turn.work_id.chars().any(char::is_control)
            || turn.current.revision > MAX_SAFE
            || turn.current.steps.len() > 50
            || !(1..=50).contains(&turn.steps.len())
            || !turn
                .current
                .steps
                .iter()
                .chain(&turn.steps)
                .all(Step::valid)
        {
            return Err(INVALID);
        }
        if !relai_work::read_authority::fingerprint_valid(principal)
            || turn.task.owner != principal
            || turn.task.id != turn.work_id
            || turn.task.workspace != turn.workspace
            || (!turn.workspace.is_empty() && !aliases.contains(&turn.workspace))
        {
            return Err(DENIED);
        }
        Ok(turn)
    }

    fn decide(self) -> ActionResult {
        let candidate = Step::ordered(self.steps);
        // A supplied nonempty list may lose all its display titles in the
        // shared sanitizer; the stock writer still compares the empty result.
        let changed = self.current.steps != candidate;
        let revision = self.current.revision + u64::from(changed);
        if revision > MAX_SAFE {
            return Err(INVALID);
        }
        let message = if changed {
            let count = candidate.len();
            let plural = if count == 1 { "" } else { "s" };
            format!("Task plan updated with {count} step{plural}.")
        } else {
            "Task plan is unchanged.".to_owned()
        };
        let check_goal = candidate.iter().any(|step| step.status == "completed")
            && candidate
                .iter()
                .all(|step| matches!(step.status.as_str(), "completed" | "blocked" | "skipped"));
        let completion = self
            .goal
            .filter(|goal| {
                goal.active
                    && goal.mode == "goal"
                    && goal.strategy == "fixed"
                    && self.task.active_calls == 1
                    && check_goal
            })
            .map(|_| {
                let mut blocked = Vec::new();
                for step in candidate.iter().filter(|step| step.status == "blocked") {
                    if !blocked.is_empty() {
                        blocked.extend(utf16("; "));
                    }
                    blocked.extend_from_slice(&step.title);
                }
                if blocked.is_empty() {
                    utf16("Completed all planned work steps.")
                } else {
                    let mut summary = utf16("Completed feasible plan steps; externally blocked: ");
                    summary.extend(blocked.into_iter().take(650));
                    summary
                }
            });
        Ok(json!({
            "ok":true, "work_id":self.work_id, "workspace":self.workspace, "message":message,
            "changed":changed, "checkGoal":check_goal, "plan":Plan {revision, steps:candidate}, "completion":completion
        }))
    }
}

impl LiveReadProfile {
    pub fn prepare_installed_plan(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        let turn = PlanTurn::parse(args, principal, &aliases)?;
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope: InstalledPreparedScope {
                workspace_alias: turn.workspace.clone(),
                work_id: Some(turn.work_id.clone()),
                work_phase: WorkPhase::Host,
                clear_revision: None,
            },
            execute: Box::new(move |_, channel| {
                self.with_verified_state(|_, _, _| {
                    channel.started()?;
                    turn.decide()
                })
            }),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ACTOR: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

    fn step(title: &str, status: &str) -> Value {
        json!({"id":[],"title":utf16(title),"status":status,"detail":[]})
    }
    fn command() -> Value {
        json!({
            "action":"plan","workspace":"repo","work_id":"w",
            "task":{"id":"w","owner":ACTOR,"workspace":"repo","activeCalls":1},
            "goal":null, "current":{"revision":3,"steps":[]},
            "steps":[step("A", "completed"),step("B", "blocked"),step("C", "skipped")]
        })
    }
    fn decide(input: Value) -> ActionResult {
        PlanTurn::parse(
            input.as_object().unwrap().clone(),
            ACTOR,
            &BTreeSet::from(["repo".to_owned()]),
        )?
        .decide()
    }
    #[test]
    fn preserves_order_and_retries_the_exact_plan_without_a_second_revision() {
        let mut input = command();
        input["steps"][0]["title"] = json!([0xd800]);
        input["steps"][1]["id"] = json!(utf16("same"));
        input["steps"][2]["id"] = json!(utf16("same"));
        let first = decide(input.clone()).unwrap();
        assert_eq!(first["plan"]["revision"], 4);
        assert_eq!(first["plan"]["steps"][0]["id"], json!(utf16("step-1")));
        assert_eq!(first["plan"]["steps"][0]["title"], json!([0xd800]));
        assert_eq!(first["message"], "Task plan updated with 3 steps.");
        assert!(first["completion"].is_null());
        input["current"] = first["plan"].clone();
        let retry = decide(input.clone()).unwrap();
        assert_eq!(retry["changed"], false);
        assert_eq!(retry["message"], "Task plan is unchanged.");
        assert_eq!(retry["plan"], first["plan"]);
        input["steps"].as_array_mut().unwrap().swap(1, 2);
        assert_eq!(decide(input).unwrap()["plan"]["revision"], 5);
    }
    #[test]
    fn supplied_but_sanitized_away_titles_do_not_admit_an_empty_request() {
        let mut input = command();
        input["current"]["steps"] = json!([step("A", "pending")]);
        input["steps"] = json!([step("", "completed")]);
        let published = decide(input.clone()).unwrap();
        assert_eq!(published["plan"], json!({"revision":4,"steps":[]}));
        assert_eq!(published["message"], "Task plan updated with 0 steps.");
        assert_eq!(published["checkGoal"], false);
        assert!(published["completion"].is_null());
        input["current"] = published["plan"].clone();
        assert_eq!(decide(input.clone()).unwrap()["changed"], false);
        input["steps"] = json!([]);
        assert!(decide(input).is_err());
    }
    #[test]
    fn only_a_sole_active_fixed_goal_closes_after_a_completed_step() {
        let mut input = command();
        input["goal"] = json!({"active":true, "mode":"goal","strategy":"fixed"});
        let summary = "Completed feasible plan steps; externally blocked: B";
        assert_eq!(
            decide(input.clone()).unwrap()["completion"],
            json!(utf16(summary))
        );
        for (pointer, value) in [
            ("/goal/active", json!(false)),
            ("/goal/mode", json!("loop")),
            ("/goal/strategy", json!("adaptive")),
            ("/task/activeCalls", json!(2)),
            ("/steps/0/status", json!("blocked")),
            ("/steps/1/status", json!("pending")),
        ] {
            let mut other = input.clone();
            *other.pointer_mut(pointer).unwrap() = value;
            assert!(decide(other).unwrap()["completion"].is_null());
        }
        input["steps"] = json!([step("A", "completed")]);
        let done = decide(input).unwrap();
        assert_eq!(
            done["completion"],
            json!(utf16("Completed all planned work steps."))
        );
        assert_eq!(done["checkGoal"], true);
        assert_eq!(done["message"], "Task plan updated with 1 step.");
    }
    #[test]
    fn an_admitted_projectless_plan_does_not_bind_or_change_actor() {
        let mut input = command();
        input["workspace"] = json!("");
        input["task"]["workspace"] = json!("");
        assert_eq!(decide(input.clone()).unwrap()["workspace"], "");
        for (pointer, value) in [
            ("/work_id", json!("other")),
            ("/task/owner", json!("foreign")),
            ("/workspace", json!("repo")),
            ("/steps", json!([])),
            ("/steps/0/title", json!([65536])),
        ] {
            let mut other = input.clone();
            *other.pointer_mut(pointer).unwrap() = value;
            assert!(decide(other).is_err());
        }
        input["steps"] = json!(vec![step("A", "pending"); 51]);
        assert!(decide(input).is_err());
    }
}
