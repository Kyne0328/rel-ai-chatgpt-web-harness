//! Installed review replay. A saved review is data, never authority.
//! The existing application writer alone binds Work; only the authenticated
//! reader may select a checkpoint inside its own private state directory.
use super::{
    LiveReadProfile, PreparePolicy, PreparedReadEffect, ReadPreparation, ReadTarget,
    WorkSettlementAck, effect::leased_work_stamp,
};
use crate::installed_action_protocol::{
    InstalledAction, InstalledPreparedAction, InstalledPreparedScope, WorkPhase,
};
use relai_read_action::{profile_is_exclusive_to_service, with_review_checkpoint};
use relai_review_replay::{RecordError, project_saved_record, valid_checkpoint_id};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, io};

const INVALID: &str = "INVALID_TOOL_ARGUMENTS";
const UNAVAILABLE: &str = "REVIEW_CHECKPOINT_UNAVAILABLE";

fn checkpoint_id(args: &Map<String, Value>) -> Result<&str, &'static str> {
    let id = args
        .get("checkpointId")
        .and_then(Value::as_str)
        .filter(|id| valid_checkpoint_id(id))
        .ok_or(INVALID)?;
    if args.keys().any(|key| {
        !matches!(
            key.as_str(),
            "workspace" | "checkpointId" | "action" | "work_id"
        )
    }) || args.get("action").is_some_and(|action| {
        !action
            .as_str()
            .is_some_and(|text| matches!(relai_config_domain::config::trim(text), "" | "replay"))
    }) {
        return Err(INVALID);
    }
    Ok(id)
}

impl LiveReadProfile {
    pub fn prepare_installed_replay(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
        connector: bool,
    ) -> Result<InstalledAction, &'static str> {
        // Validate the whole variant before a first-bind intent could be sent.
        let id = checkpoint_id(&args)?.to_owned();
        let preparation = self.prepare_with_policy(
            &args,
            principal,
            &aliases,
            connector,
            PreparePolicy {
                configured: |a, _, _| checkpoint_id(a).map(|_| ()),
                direct: None,
            },
        )?;
        match preparation {
            ReadPreparation::Ready(effect) => Ok(InstalledAction::Ready(
                self.replay_ready(aliases, effect, id),
            )),
            ReadPreparation::NeedsSettlement(pending) => Ok(InstalledAction::WorkScope {
                intent: pending.work_intent().clone(),
                settle: Box::new(move |receipt| {
                    let ack = serde_json::from_value::<WorkSettlementAck>(receipt)
                        .map_err(|_| "NATIVE_WORK_SETTLEMENT_UNAVAILABLE")?;
                    let effect = self.prepare_settled_read(pending, ack, &aliases)?;
                    Ok(self.replay_ready(aliases, effect, id))
                }),
            }),
        }
    }

    fn replay_ready(
        self,
        aliases: BTreeSet<String>,
        effect: PreparedReadEffect,
        id: String,
    ) -> InstalledPreparedAction {
        let scope = InstalledPreparedScope {
            workspace_alias: effect.workspace().to_owned(),
            work_id: effect.work_id().map(str::to_owned),
            work_phase: if effect.work_id().is_some() {
                WorkPhase::Active
            } else {
                WorkPhase::Independent
            },
            clear_revision: effect.clear_revision(),
        };
        InstalledPreparedAction {
            scope,
            execute: Box::new(move |request_id, started| {
                self.with_actor(
                    effect.work_id().is_some(),
                    &effect.fingerprint,
                    &aliases,
                    effect.connector,
                    |actor, config| {
                        let before = leased_work_stamp(actor, &effect, request_id)?;
                        effect.verify(actor, config, false)?;
                        let ReadTarget::Configured { workspace, .. } = &effect.target else {
                            return Err("DIRECT_FILESYSTEM_SCOPE_CONFLICT");
                        };
                        if !profile_is_exclusive_to_service(config, actor.profile) {
                            return Err(UNAVAILABLE);
                        }
                        let key = format!("{:x}", Sha256::digest(workspace.root.as_os_str().as_encoded_bytes()));
                        let key = &key[..32];
                        started.started()?;
                        let record = with_review_checkpoint(actor.profile, key, &id, |bytes| {
                            project_saved_record(bytes, key, &id)
                        });
                        effect.verify(actor, config, false)?;
                        if leased_work_stamp(actor, &effect, request_id)? != before {
                            return Err("TASK_HISTORY_UNAVAILABLE");
                        }
                        if !profile_is_exclusive_to_service(config, actor.profile) {
                            return Err(UNAVAILABLE);
                        }
                        match record {
                            // Private wire only: don't parse projected JSON into a
                            // sorted map, or lose legacy escaped surrogate units.
                            Ok(Ok(receipt)) => Ok(json!({"ok":true,"replayJson":receipt})),
                            Ok(Err(RecordError::IntegrityMismatch)) => Ok(json!({
                                "ok":false,"error":format!("Review checkpoint {id} failed its integrity check.")
                            })),
                            Ok(Err(RecordError::WrongWorkspace)) => Ok(json!({
                                "ok":false,"error":format!("Review checkpoint {id} belongs to a different workspace.")
                            })),
                            Ok(Err(RecordError::Invalid)) => Ok(json!({
                                "ok":false,"errorCode":"DURABLE_STATE_READ_FAILED",
                                "error":format!("State file {id}.json is unreadable or invalid.")
                            })),
                            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(json!({
                                "ok":false,"error":format!("Unknown review checkpoint: {id}")
                            })),
                            Err(_) => Err(UNAVAILABLE),
                        }
                    },
                )
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_is_an_exact_public_variant_not_all_changes() {
        let id = "review_f2JSfH59oyIkuZi95N6nqzFcldaUZnVe";
        for args in [
            json!({"workspace":"p","action":"replay","checkpointId":id}),
            json!({"work_id":"work","checkpointId":id}),
        ] {
            assert_eq!(checkpoint_id(args.as_object().unwrap()), Ok(id));
        }
        for args in [
            json!({"checkpointId":id,"action":"restore"}),
            json!({"checkpointId":id,"root":"/tmp"}),
            json!({"checkpointId":id,"taskProgress":{}}),
            json!({"checkpointId":id,"workspaceKey":"outside"}),
            json!({"checkpointId":id,"independent":true}),
            json!({"checkpointId":"review_../other-workspace"}),
            json!({"action":"replay"}),
        ] {
            assert_eq!(checkpoint_id(args.as_object().unwrap()), Err(INVALID));
        }
    }
}
