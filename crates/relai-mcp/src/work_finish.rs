//! Live installed Work Finish/Complete. The host retains validation evidence,
//! private paths, process handles and its only terminal writer. Rust decides
//! whether to record an iteration, wait for evidence, drain, or close. No
//! second database writer or inferred projectless-only fallback is allowed.
use crate::{
    installed_action_protocol::{
        ActionResult, InstalledAction, InstalledPreparedAction, InstalledPreparedScope, WorkPhase,
    },
    live_read::LiveReadProfile,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

const DENIED: &str = "AUTHORIZATION_DENIED";
const INVALID: &str = "INVALID_TOOL_ARGUMENTS";
const STALE: &str = "NATIVE_WORK_FINISH_UNAVAILABLE";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Finish {
    action: String,
    work_id: String,
    workspace: String,
    owner: String,
    epoch: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Goal {
    mode: String,
    strategy: String,
    active: bool,
    stopped: bool,
    achieved: bool,
    revision: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Observation {
    work_id: String,
    owner: String,
    epoch: String,
    status: String,
    completion_known: bool,
    goal: Option<Goal>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Drain {
    work_id: String,
    owner: String,
    epoch: String,
    complete: bool,
}

impl Finish {
    fn parse(
        args: Map<String, Value>,
        principal: &str,
        aliases: &BTreeSet<String>,
    ) -> Result<Self, &'static str> {
        let turn: Self = serde_json::from_value(Value::Object(args)).map_err(|_| INVALID)?;
        if !matches!(turn.action.as_str(), "finish" | "complete")
            || turn.work_id.is_empty()
            || turn.work_id.encode_utf16().count() > 200
            || turn.work_id.chars().any(char::is_control)
            || turn
                .epoch
                .parse::<u64>()
                .ok()
                .map(|n| n.to_string())
                .as_deref()
                != Some(turn.epoch.as_str())
        {
            return Err(INVALID);
        }
        if principal != turn.owner
            || !relai_work::read_authority::fingerprint_valid(principal)
            || (!turn.workspace.is_empty() && !aliases.contains(&turn.workspace))
        {
            return Err(DENIED);
        }
        Ok(turn)
    }

    fn request(&self, stage: &str) -> Value {
        json!({"workId":self.work_id, "owner":self.owner, "epoch":self.epoch,
            "action":self.action, "stage":stage})
    }

    fn run(&self, mut exchange: impl FnMut(Value) -> ActionResult) -> ActionResult {
        let observed: Observation =
            serde_json::from_value(exchange(self.request("observe"))?).map_err(|_| STALE)?;
        if observed.work_id != self.work_id
            || observed.owner != self.owner
            || observed.epoch != self.epoch
        {
            return Err(STALE);
        }
        let revision = observed.goal.as_ref().map(|goal| goal.revision);
        let result = |kind: &str| {
            Ok(
                json!({"ok":true, "work_id":self.work_id, "workspace":self.workspace,
                "completionSource":format!("relai_work:{}",self.action),
                "epoch":self.epoch, "revision":revision, "kind":kind}),
            )
        };
        let duplicate = observed.completion_known || observed.status == "completed";
        if !duplicate {
            match observed.status.as_str() {
                "failed" | "cancelled" => return Err("INVALID_TASK_STATE"),
                "queued"
                | "planning"
                | "running"
                | "waiting_for_approval"
                | "blocked"
                | "validating"
                | "validation_failed"
                | "inactive" => {}
                _ => return Err(STALE),
            }
            if let Some(goal) = &observed.goal {
                if !matches!(goal.mode.as_str(), "goal" | "loop")
                    || !matches!(goal.strategy.as_str(), "adaptive" | "fixed")
                    || goal.revision > 9_007_199_254_740_991
                {
                    return Err(STALE);
                }
                // Only explicit Complete can terminate a live Loop. Finish on
                // a paused Loop must not resume, complete, or record a step.
                if goal.mode == "loop" && !goal.stopped && self.action == "finish" {
                    return result(if goal.active {
                        "iteration"
                    } else {
                        "loopPending"
                    });
                }
                // Explicit Complete is never an override for missing Goal
                // evidence. The ordinary validator refreshes stale receipts.
                if goal.mode == "goal" && goal.strategy == "adaptive" && !goal.achieved {
                    return result(if goal.active {
                        "evaluate"
                    } else {
                        "goalPending"
                    });
                }
            }
        }
        if !self.workspace.is_empty() {
            let receipt: Drain =
                serde_json::from_value(exchange(self.request("drain"))?).map_err(|_| STALE)?;
            if receipt.work_id != self.work_id
                || receipt.owner != self.owner
                || receipt.epoch != self.epoch
            {
                return Err(STALE);
            }
            // A historical success remains a duplicate observation. Its
            // cleanup facts are returned even if there are current leftovers.
            if !receipt.complete && !duplicate {
                return result("blocked");
            }
        }
        result(if duplicate { "duplicate" } else { "close" })
    }
}

impl LiveReadProfile {
    pub fn prepare_installed_finish(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        let turn = Finish::parse(args, principal, &aliases)?;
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
                    turn.run(|request| channel.work_finish(request))
                })
            }),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ACTOR: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

    fn turn(action: &str, workspace: &str) -> Finish {
        let args = json!({"action":action,"work_id":"owned","epoch":"7","owner":ACTOR,"workspace":workspace});
        Finish::parse(
            args.as_object().unwrap().clone(),
            ACTOR,
            &BTreeSet::from(["project".into()]),
        )
        .unwrap()
    }

    fn scope() -> Value {
        json!({"owner":ACTOR,"epoch":"7","workId":"owned","status":"running","completionKnown":false,"goal":null})
    }

    fn evaluate(
        action: &str,
        workspace: &str,
        facts: Value,
        complete: bool,
    ) -> (ActionResult, Vec<String>) {
        let mut order = vec![];
        let response = turn(action, workspace).run(|request| {
            assert_eq!(request["workId"], "owned");
            assert_eq!(request["action"], action);
            assert_eq!(request["epoch"], "7");
            order.push(request["stage"].as_str().unwrap().to_string());
            Ok(match order.last().unwrap().as_str() {
                "observe" => facts.clone(),
                "drain" => json!({"owner":ACTOR,"epoch":"7","workId":"owned","complete":complete}),
                _ => panic!("unexpected host capability"),
            })
        });
        (response, order)
    }

    #[test]
    fn loop_iteration_does_not_drain_but_complete_does() {
        let mut facts = scope();
        facts["goal"] = json!({"mode":"loop","strategy":"fixed","revision":4,"active":true,"stopped":false,"achieved":false});
        for (active, stopped, kind) in [
            (true, false, "iteration"),
            (false, false, "loopPending"),
            (false, true, "close"),
        ] {
            facts["goal"]["active"] = json!(active);
            facts["goal"]["stopped"] = json!(stopped);
            let (body, order) = evaluate("finish", "project", facts.clone(), true);
            assert_eq!(body.unwrap()["kind"], kind);
            assert_eq!(order.len(), if stopped { 2 } else { 1 });
            let (body, order) = evaluate("complete", "project", facts.clone(), true);
            assert_eq!(order, ["observe", "drain"]);
            let body = body.unwrap();
            assert_eq!(body["kind"], "close");
            assert_eq!(body["completionSource"], "relai_work:complete");
            assert_eq!(body["revision"], 4);
        }
    }

    #[test]
    fn adaptive_requires_evidence_and_only_running_goals_can_record_progress() {
        for action in ["finish", "complete"] {
            let mut facts = scope();
            for (active, achieved, kind) in [
                (true, false, "evaluate"),
                (false, false, "goalPending"),
                (false, true, "close"),
            ] {
                facts["goal"] = json!({"mode":"goal","strategy":"adaptive","revision":7,"active":active,"stopped":false,"achieved":achieved});
                let (body, order) = evaluate(action, "project", facts.clone(), true);
                assert_eq!(body.unwrap()["kind"], kind);
                assert_eq!(order.len(), if achieved { 2 } else { 1 });
            }
        }
    }

    #[test]
    fn no_second_drain_on_failure_and_no_cleanup_for_projectless_work() {
        for action in ["finish", "complete"] {
            let (body, order) = evaluate(action, "", scope(), false);
            assert_eq!(body.unwrap()["kind"], "close");
            assert_eq!(order, ["observe"]);
            let (body, order) = evaluate(action, "project", scope(), false);
            assert_eq!(body.unwrap()["kind"], "blocked");
            assert_eq!(order, ["observe", "drain"]);
            let mut complete = scope();
            complete["status"] = json!("completed");
            let (body, order) = evaluate(action, "project", complete, false);
            assert_eq!(body.unwrap()["kind"], "duplicate");
            assert_eq!(order, ["observe", "drain"]);
            let mut called = 0;
            assert_eq!(
                turn(action, "project").run(|_| {
                    called += 1;
                    if called == 1 {
                        Ok(scope())
                    } else {
                        Err("lost")
                    }
                }),
                Err("lost")
            );
            assert_eq!(called, 2);
        }
    }

    #[test]
    fn foreign_alias_epoch_terminal_and_wrong_drain_fail_closed() {
        let mut args = json!({"action":"finish","work_id":"owned","owner":ACTOR,"workspace":"unknown","epoch":"0"});
        assert!(matches!(
            Finish::parse(args.as_object().unwrap().clone(), ACTOR, &BTreeSet::new()),
            Err(DENIED)
        ));
        args["workspace"] = json!("");
        assert!(matches!(
            Finish::parse(args.as_object().unwrap().clone(), "other", &BTreeSet::new()),
            Err(DENIED)
        ));
        for field in ["epoch", "owner", "workId"] {
            let mut facts = scope();
            facts[field] = json!("foreign");
            let (body, order) = evaluate("complete", "project", facts, true);
            assert_eq!(body, Err(STALE));
            assert_eq!(order, ["observe"]);
            let mut drain = json!({"owner":ACTOR,"epoch":"7","workId":"owned","complete":true});
            drain[field] = json!("foreign");
            assert_eq!(
                turn("complete", "project").run(|request| {
                    Ok(if request["stage"] == "observe" {
                        scope()
                    } else {
                        drain.clone()
                    })
                }),
                Err(STALE)
            );
        }
        for status in ["cancelled", "failed"] {
            let mut facts = scope();
            facts["status"] = json!(status);
            let (body, order) = evaluate("finish", "project", facts, true);
            assert_eq!(body, Err("INVALID_TASK_STATE"));
            assert_eq!(order, ["observe"]);
        }
    }
}
