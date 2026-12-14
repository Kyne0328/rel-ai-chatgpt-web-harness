//! Ordinary Work Stop. A controller is not a Work row: the live host alone
//! owns the fallback registry and the current operation's AbortControllers.
//! Choose one finite scope, require one acknowledgement in the same turn,
//! and never retry after issuing the intent. No task or process is closed here.
use crate::{
    installed_action_protocol::{
        ActionResult, InstalledAction, InstalledPreparedAction, InstalledPreparedScope, WorkPhase,
    },
    live_read::LiveReadProfile,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

const DENIED: &str = "AUTHORIZATION_DENIED";
const INVALID: &str = "INVALID_TOOL_ARGUMENTS";
const MISSING: &str = "NATIVE_WORK_STOP_UNAVAILABLE";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Stop {
    action: String,
    work_id: String,
    owner: String,
    workspace: String,
    epoch: String,
    // JavaScript identifiers are bounded in UTF-16 code units.
    operation: Vec<u16>,
    tracker: Vec<u16>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Receipt {
    work_id: String,
    status: String,
    owner: String,
    epoch: String,
    tracked: Vec<String>,
    fallback: Vec<String>,
    cancelled: bool,
    stopping: bool,
}

pub(crate) fn control_authorized(owner: &str, actor: &str, dashboard: bool) -> bool {
    relai_work::read_authority::fingerprint_valid(owner)
        && if dashboard {
            actor == URL_SAFE_NO_PAD.encode(Sha256::digest(b"local:trusted"))
        } else {
            actor == owner
        }
}
pub(crate) fn active_control_status(status: &str) -> bool {
    matches!(
        status,
        "queued"
            | "planning"
            | "running"
            | "waiting_for_approval"
            | "blocked"
            | "validating"
            | "validation_failed"
            | "inactive"
    )
}

impl Stop {
    fn parse(
        args: Map<String, Value>,
        principal: &str,
        aliases: &BTreeSet<String>,
        dashboard: bool,
    ) -> Result<Self, &'static str> {
        let turn: Self = serde_json::from_value(Value::Object(args)).map_err(|_| INVALID)?;
        if turn.action != "stop"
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
            || turn.operation.len() > 200
            || turn.tracker.len() > 200
            || turn.operation.is_empty() != turn.tracker.is_empty()
        {
            return Err(INVALID);
        }
        if !control_authorized(&turn.owner, principal, dashboard)
            || (!turn.workspace.is_empty() && !aliases.contains(&turn.workspace))
        {
            return Err(DENIED);
        }
        Ok(turn)
    }

    fn scope(&self) -> &'static str {
        if self.operation.is_empty() {
            "work"
        } else if self
            .operation
            .starts_with(&"fallback_".encode_utf16().collect::<Vec<_>>())
        {
            "operation"
        } else {
            "tracked"
        }
    }

    fn intent(&self) -> Value {
        json!({"workId": self.work_id,"owner":self.owner,"epoch":self.epoch,"scope":self.scope()})
    }

    fn complete(&self, facts: Value) -> ActionResult {
        let facts: Receipt = serde_json::from_value(facts).map_err(|_| MISSING)?;
        if facts.work_id != self.work_id
            || facts.owner != self.owner
            || facts.epoch != self.epoch
            || !active_control_status(&facts.status)
        {
            return Err(MISSING);
        }
        let mut seen = BTreeSet::new();
        let mut ids = Vec::new();
        let fallback = if facts.cancelled || facts.stopping {
            if self.scope() == "tracked" || facts.fallback.is_empty() {
                return Err(MISSING);
            }
            facts.fallback
        } else {
            Vec::new()
        };
        for (rows, target) in [(facts.tracked, &self.tracker), (fallback, &self.operation)] {
            for id in rows {
                if id.is_empty()
                    || id.encode_utf16().count() > 200
                    || id.chars().any(char::is_control)
                    || (!target.is_empty() && !id.encode_utf16().eq(target.iter().copied()))
                {
                    return Err(MISSING);
                }
                if seen.insert(id.clone()) {
                    ids.push(id);
                }
            }
        }
        let count = ids.len();
        let message = match count {
            0 => "No matching running task operation needed to be stopped.".to_owned(),
            1 => "Stop requested for 1 running operation.".to_owned(),
            n => format!("Stop requested for {n} running operations."),
        };
        Ok(
            json!({"ok":true,"work_id":self.work_id,"status":facts.status,"epoch":self.epoch,
            "operation":self.operation,"duplicate":count == 0,"stoppedOperationIds":ids,
            "stoppedOperationCount":count,"message":message}),
        )
    }
}

impl LiveReadProfile {
    pub fn prepare_installed_stop(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
        dashboard: bool,
    ) -> Result<InstalledAction, &'static str> {
        let turn = Stop::parse(args, principal, &aliases, dashboard)?;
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
                    turn.complete(channel.work_stop(turn.intent())?)
                })
            }),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ACTOR: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

    fn stop(target: &str, actor: &str, dashboard: bool) -> Result<Stop, &'static str> {
        let id = target.encode_utf16().collect::<Vec<_>>();
        let args = json!({"action":"stop","workspace":"project","work_id":"w","owner":ACTOR,"epoch":"0",
            "operation":id,"tracker":id});
        Stop::parse(
            args.as_object().unwrap().clone(),
            actor,
            &BTreeSet::from(["project".to_string()]),
            dashboard,
        )
    }
    fn receipt() -> Value {
        json!({"workId":"w","owner":ACTOR,"epoch":"0","status":"planning",
            "tracked":["a","fallback_b"],"fallback":["fallback_b","fallback_c"],"cancelled":false,"stopping":true})
    }
    #[test]
    fn all_live_origins_merge_in_tracker_order_without_cancelling_the_task() {
        let turn = stop("", ACTOR, false).unwrap();
        assert_eq!(turn.scope(), "work");
        let body = turn.complete(receipt()).unwrap();
        assert_eq!(
            body["stoppedOperationIds"],
            json!(["a", "fallback_b", "fallback_c"])
        );
        assert_eq!(body["message"], "Stop requested for 3 running operations.");
        assert_eq!(body["status"], "planning");
        assert_eq!(body["duplicate"], false);
    }
    #[test]
    fn target_mismatch_cannot_suppress_the_independent_tracker_or_leak_a_sibling() {
        let turn = stop("fallback_b", ACTOR, false).unwrap();
        assert_eq!(turn.scope(), "operation");
        let mut ack = receipt();
        assert!(turn.complete(ack.clone()).is_err());
        ack["stopping"] = json!(false);
        ack["tracked"] = json!(["fallback_b"]);
        let body = turn.complete(ack.clone()).unwrap();
        assert_eq!(body["stoppedOperationIds"], json!(["fallback_b"]));
        assert_eq!(body["message"], "Stop requested for 1 running operation.");
        ack["tracked"] = json!([]);
        let body = turn.complete(ack.clone()).unwrap();
        assert_eq!(body["duplicate"], true);
        assert_eq!(body["stoppedOperationCount"], 0);
        assert_eq!(
            stop("nonfallback", ACTOR, false).unwrap().scope(),
            "tracked"
        );
        for (key, bad) in [
            ("owner", "other"),
            ("epoch", "1"),
            ("workId", "other"),
            ("status", "cancelled"),
        ] {
            let mut stale = ack.clone();
            stale[key] = json!(bad);
            assert!(turn.complete(stale).is_err());
        }
    }
    #[test]
    fn only_the_private_dashboard_actor_may_control_another_principals_task() {
        let local = URL_SAFE_NO_PAD.encode(Sha256::digest(b"local:trusted"));
        assert!(stop("", &local, false).is_err());
        assert!(stop("", &local, true).is_ok());
        assert!(stop("", ACTOR, true).is_err());
        assert!(stop(&"x".repeat(201), ACTOR, false).is_err());
    }
}
