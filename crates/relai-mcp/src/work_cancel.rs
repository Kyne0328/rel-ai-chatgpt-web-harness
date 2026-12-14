//! One installed Work cancellation, never a second Work writer. Rust chooses
//! whether the host may mutate controllers and which workspace may be cleaned.
//! Terminal retries cannot enter the active path. Sensitive fields stay in
//! request-private slots and cannot be supplied by a caller or exposed on IPC.
use crate::{
    installed_action_protocol::{
        ActionResult, InstalledAction, InstalledPreparedAction, InstalledPreparedScope, WorkPhase,
    },
    live_read::LiveReadProfile,
    work_stop::{active_control_status, control_authorized},
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

const MISSING: &str = "NATIVE_WORK_CANCEL_UNAVAILABLE";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cancel {
    action: String,
    work_id: String,
    owner: String,
    workspace: String,
    epoch: String,
    status: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Facts {
    work_id: String,
    owner: String,
    epoch: String,
    initial: String,
    status: String,
    held: bool,
    cleaned: bool,
    duplicate: bool,
    end_reason: bool,
    terminal_reason: bool,
    activity: bool,
    ended_at: bool,
    cancelled_at: bool,
}

impl Cancel {
    fn terminal(&self) -> bool {
        self.status == "cancelled"
    }

    fn parse(
        args: Map<String, Value>,
        actor: &str,
        aliases: &BTreeSet<String>,
        dashboard: bool,
    ) -> Result<Self, &'static str> {
        const INVALID: &str = "INVALID_TOOL_ARGUMENTS";
        let turn: Self = serde_json::from_value(Value::Object(args)).map_err(|_| INVALID)?;
        if turn.action != "cancel"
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
            || !(turn.terminal() || active_control_status(&turn.status))
        {
            return Err(INVALID);
        }
        if !control_authorized(&turn.owner, actor, dashboard)
            || (!turn.workspace.is_empty() && !aliases.contains(&turn.workspace))
        {
            return Err("AUTHORIZATION_DENIED");
        }
        Ok(turn)
    }

    fn intent(&self) -> Value {
        let (command, cleanup) = if self.terminal() {
            ("observe", "")
        } else {
            ("cancel", self.workspace.as_str())
        };
        json!({"workId":self.work_id,"owner":self.owner,"epoch":self.epoch,
            "command":command,"cleanupWorkspace":cleanup})
    }

    fn complete(&self, receipt: Value) -> ActionResult {
        let facts: Facts = serde_json::from_value(receipt).map_err(|_| MISSING)?;
        let requested = facts.initial == "cancelling";
        let pending = facts.status == "cancelling";
        let cleanup = !self.terminal() && !self.workspace.is_empty();
        if facts.work_id != self.work_id
            || facts.epoch != self.epoch
            || facts.owner != self.owner
            || facts.cleaned != cleanup
            || (!requested && facts.initial != "cancelled")
            || (!pending && facts.status != "cancelled")
            || (pending && !requested)
            || (pending && (facts.ended_at || facts.cancelled_at))
            || (facts.held && !pending)
            || (self.terminal() && (requested || !facts.duplicate))
            || (!self.terminal() && (!facts.terminal_reason || !facts.end_reason))
        {
            return Err(MISSING);
        }
        // The request controls reason and partial progress; a synchronously
        // released hold may supply a later terminal timestamp and status.
        let end_reason = if facts.end_reason {
            "endReason"
        } else {
            "explicit_cancellation"
        };
        let reason = if facts.terminal_reason {
            "terminalReason"
        } else if facts.activity {
            "currentActivity"
        } else {
            "Work session cancelled."
        };
        let ended_at = facts.ended_at.then_some("endedAt");
        let cancelled_at = if facts.cancelled_at {
            Some("cancelledAt")
        } else {
            ended_at
        };
        let mut body = json!({"ok":true,"work_id":self.work_id,"epoch":self.epoch,"status":facts.status,
          "duplicate":facts.duplicate,"endReason":end_reason,"terminalReason":reason,"endedAt":ended_at,
          "cancelledAt":cancelled_at,"progress":null});
        if cleanup {
            body["processCleanup"] = Value::Null;
        }
        Ok(body)
    }
}

impl LiveReadProfile {
    pub fn prepare_installed_cancel(
        self,
        args: Map<String, Value>,
        actor: &str,
        aliases: BTreeSet<String>,
        dashboard: bool,
    ) -> Result<InstalledAction, &'static str> {
        let turn = Cancel::parse(args, actor, &aliases, dashboard)?;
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
    const OWNER: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    fn request(status: &str, workspace: &str) -> Cancel {
        let args = json!({"action":"cancel","work_id":"w","owner":OWNER,
            "workspace":workspace,"epoch":"5","status":status});
        Cancel::parse(
            args.as_object().unwrap().clone(),
            OWNER,
            &BTreeSet::from(["p".to_owned()]),
            false,
        )
        .unwrap()
    }
    fn ack() -> Value {
        json!({"workId":"w","owner":OWNER,"epoch":"5","initial":"cancelling","status":"cancelling",
          "held":true,"cleaned":true,"duplicate":false,"endReason":true,"terminalReason":true,"activity":false,
          "endedAt":false,"cancelledAt":false})
    }
    #[test]
    fn pending_exec_has_no_terminal_time_and_only_authorized_cleanup() {
        let turn = request("running", "p");
        assert_eq!(turn.intent()["cleanupWorkspace"], "p");
        let body = turn.complete(ack()).unwrap();
        assert_eq!(body["status"], "cancelling");
        assert!(body["endedAt"].is_null() && body["cancelledAt"].is_null());
        assert!(body.get("processCleanup").is_some());
        for (key, bad) in [
            ("workId", json!("other")),
            ("epoch", json!("7")),
            ("owner", json!("other")),
            ("status", json!("cancelled")),
            ("cancelledAt", json!(true)),
            ("cleaned", json!(false)),
        ] {
            let mut changed = ack();
            changed[key] = bad;
            assert!(turn.complete(changed).is_err());
        }
        assert!(request("planning", "").complete(ack()).is_err());
    }
    #[test]
    fn observe_only_terminal_retry_and_time_fallback() {
        let turn = request("cancelled", "p");
        assert_eq!(turn.intent()["command"], "observe");
        assert_eq!(turn.intent()["cleanupWorkspace"], "");
        let mut receipt = ack();
        receipt["held"] = json!(false);
        receipt["status"] = json!("cancelled");
        receipt["endedAt"] = json!(true);
        let body = request("planning", "p").complete(receipt.clone()).unwrap();
        assert_eq!(body["cancelledAt"], "endedAt");
        assert!(turn.complete(receipt.clone()).is_err());
        receipt["cleaned"] = json!(false);
        receipt["duplicate"] = json!(true);
        receipt["initial"] = json!("cancelled");
        receipt["terminalReason"] = json!(false);
        receipt["activity"] = json!(true);
        let body = turn.complete(receipt).unwrap();
        assert!(body.get("processCleanup").is_none());
        assert_eq!(body["terminalReason"], "currentActivity");
        assert_eq!(body["duplicate"], true);
    }
}
