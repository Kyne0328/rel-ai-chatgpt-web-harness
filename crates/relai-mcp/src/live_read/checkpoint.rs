//! Shared live-review admission and the Linux installed checkpoint issuer.
//! Only Checkpoint can request a private source review and publish a review record.
//! Tidy Plan uses separate Git/Work facts and one bounded plan-journal ack.
//! The separate public Diff action receives constrained observations instead.
use super::{LiveReadProfile, PreparePolicy, ReadTarget, effect::leased_work_stamp};
use crate::installed_action_protocol::{
    InstalledAction, InstalledPreparedAction, InstalledPreparedScope, WorkPhase,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use relai_read_action::profile_is_exclusive_to_service;
use relai_review_replay::{MAX_RECORD_BYTES, project_saved_record};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Map, Value, json, value::RawValue};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

mod commit;
mod draft_pr;
mod push;
pub(crate) use push::{plain_branch as push_plain_branch, safe_remote as push_safe_remote};
mod restore;
mod store;
mod tidy;
#[cfg(test)]
mod tests;

const INVALID: &str = "INVALID_TOOL_ARGUMENTS";
const UNAVAILABLE: &str = "REVIEW_CHECKPOINT_UNAVAILABLE";
const UNKNOWN: &str = "REVIEW_CHECKPOINT_OUTCOME_UNKNOWN";
const BAD_DIFF: &str = "REVIEW_CHECKPOINT_REVIEW_FAILED";

struct Record {
    key: String,
    id: String,
    bytes: String,
    response: String,
}

struct Selection {
    scope: &'static str,
    staged: bool,
    redacted: bool,
}

fn select(args: &Map<String, Value>) -> Result<Selection, &'static str> {
    if args.get("action").and_then(Value::as_str) == Some("tidy_run") {
        tidy::apply::validate(args)?;
        return Ok(Selection { scope: "task", staged: false, redacted: false });
    }
    if args.get("action").and_then(Value::as_str) == Some("tidy_plan") {
        tidy::limit(args)?;
        return Ok(Selection {
            scope: "task",
            staged: false,
            redacted: false,
        });
    }
    let has_work = args
        .get("work_id")
        .and_then(Value::as_str)
        .is_some_and(|v| !v.trim().is_empty());
    if matches!(args.get("action").and_then(Value::as_str), Some("draft_pr" | "restore" | "commit" | "push")) {
        if !args.get("workspace").is_some_and(Value::is_string)
            || args.keys().any(|key| !matches!(key.as_str(), "action" | "workspace" | "work_id"))
            || args.get("work_id").is_some() && !has_work
        {
            return Err(INVALID);
        }
        return Ok(Selection { scope: "workspace", staged: false, redacted: false });
    }
    if !matches!(args.get("action").and_then(Value::as_str), Some("checkpoint" | "diff"))
        || !args.get("workspace").is_some_and(Value::is_string)
        || args.keys().any(|key| {
            !matches!(
                key.as_str(),
                "action"
                    | "workspace"
                    | "work_id"
                    | "scope"
                    | "staged"
                    | "path"
                    | "maxBytes"
                    | "redactSensitive"
            )
        })
        || args.get("work_id").is_some() && !has_work
        || args.get("path").is_some_and(|v| !v.is_string())
        || args.get("maxBytes").is_some_and(|v| !v.is_number())
        || ["staged", "redactSensitive"]
            .iter()
            .any(|k| args.get(*k).is_some_and(|v| !v.is_boolean()))
    {
        return Err(INVALID);
    }
    let scope = match args.get("scope") {
        None if has_work => "task",
        None => "workspace",
        Some(v) if v == "workspace" => "workspace",
        Some(v) if v == "task" && has_work => "task",
        _ => return Err(INVALID),
    };
    Ok(Selection {
        scope,
        staged: args.get("staged") == Some(&Value::Bool(true)),
        redacted: args.get("redactSensitive") == Some(&Value::Bool(true)),
    })
}

impl Selection {
    fn issue(&self, alias: &str, root: &str, payload: &str) -> Result<Record, &'static str> {
        // Keep the exact JSON.stringify order and escaped UTF-16 units. Reading
        // a sorted Value and hashing its reserialization breaks v1 Replay.
        let values: BTreeMap<String, &RawValue> =
            serde_json::from_str(payload).map_err(|_| BAD_DIFF)?;
        let field = |k: &str| values.get(k).map(|v| v.get()).ok_or(BAD_DIFF);
        let text = |k: &str| serde_json::from_str::<String>(field(k)?).map_err(|_| BAD_DIFF);
        let flag = |k: &str| serde_json::from_str::<bool>(field(k)?).map_err(|_| BAD_DIFF);
        let hash = text("reviewHash")?;
        if !flag("ok")?
            || text("workspace")? != alias
            || text("reviewScope")? != self.scope
            || text("reviewedScope")? != self.scope
            || flag("staged")? != self.staged
            || flag("redactSensitive")? != self.redacted
            || flag("sensitiveValuesReturned")?
            || field("exitCode")? != "0"
            || !field("diff")?.starts_with('"')
            || !field("reviewedFiles")?.starts_with('[')
            || !field("sensitiveReview")?.starts_with('[')
            || hash.len() != 64
            || !hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || [
                "checkpointId",
                "createdAt",
                "payloadSha256",
                "replayed",
                "workspaceKey",
                "schemaVersion",
            ]
            .iter()
            .any(|k| values.contains_key(*k))
        {
            return Err(BAD_DIFF);
        }
        let mut entropy = [0u8; 24];
        SystemRandom::new()
            .fill(&mut entropy)
            .map_err(|_| UNAVAILABLE)?;
        let id = format!("review_{}", URL_SAFE_NO_PAD.encode(entropy));
        let key = format!("{:x}", Sha256::digest(root.as_bytes()))[..32].to_owned();
        let created = relai_config_domain::iso_now().map_err(|_| UNAVAILABLE)?;
        let digest = format!("{:x}", Sha256::digest(payload.as_bytes()));
        let quoted_alias = serde_json::to_string(alias).map_err(|_| UNAVAILABLE)?;
        let bytes = format!(
            r#"{{"schemaVersion":1,"checkpointId":"{id}","workspaceKey":"{key}","workspace":{quoted_alias},"createdAt":"{created}","payloadSha256":"{digest}","payload":{payload}}}"#
        );
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(UNAVAILABLE);
        }
        // Fail before publishing if the ordinary Replay reader could not use
        // this record (including duplicate keys or noncompact payload bytes).
        let projected = project_saved_record(bytes.as_bytes(), &key, &id).map_err(|_| BAD_DIFF)?;
        let prefix = projected
            .strip_suffix(r#""replayed":true}"#)
            .ok_or(BAD_DIFF)?;
        let response = format!(r#"{prefix}"replayed":false}}"#);
        Ok(Record {
            key,
            id,
            bytes,
            response,
        })
    }
}

fn outcome(
    result: Result<Value, &'static str>,
    published: bool,
    observed: bool,
) -> Result<Value, &'static str> {
    match result {
        Err(_) if published => Err(UNKNOWN),
        // Only a complete, nested refusal from the issuer proves no publication
        // occurred. A truncated response or top-level failure proves nothing.
        Err(code) if observed => Ok(json!({"ok":false,"errorCode":code,"error":
            if code == BAD_DIFF { "Cannot checkpoint an unsuccessful review." }
            else { "The review checkpoint was not saved." }
        })),
        other => other,
    }
}

impl LiveReadProfile {
    pub fn prepare_installed_review(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
        connector: bool,
    ) -> Result<InstalledAction, &'static str> {
        // The ordinary caller already completed first-bind/inline settlement
        // in its Work queue. Never initiate a second write from this reader.
        let selection = select(&args)?;
        let effect = self.prepare_effect(
            &args,
            principal,
            &aliases,
            connector,
            Some(PreparePolicy {
                configured: |a, _, _| select(a).map(|_| ()),
                direct: None,
            }),
        )?;
        if effect.is_terminal_reference() {
            return Err("TASK_NOT_ACTIVE");
        }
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
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope,
            execute: Box::new(move |request_id, channel| {
                let mut published = false;
                let mut observed = false;
                let tidy_plan = args.get("action").and_then(Value::as_str) == Some("tidy_plan");
                let mut publication = tidy::Publication::default();
                let result = self.with_actor(
                    effect.work_id().is_some(),
                    &effect.fingerprint,
                    &aliases,
                    effect.connector,
                    |actor, config| {
                        let ReadTarget::Configured { workspace, root: held } = &effect.target else {
                            return Err("DIRECT_FILESYSTEM_SCOPE_CONFLICT");
                        };
                        let root = workspace.root.to_str().ok_or(UNAVAILABLE)?;
                        let profile = actor.profile;
                        let before = leased_work_stamp(actor, &effect, request_id)?;
                        let mut verify = || {
                            self.with_verified_state(|_, _, _| {
                                effect.verify(actor, config, false)?;
                                if !profile_is_exclusive_to_service(config, profile)
                                    || leased_work_stamp(actor, &effect, request_id)? != before
                                {
                                    return Err(UNAVAILABLE);
                                }
                                Ok(())
                            })
                        };
                        verify()?;
                        channel.started()?;
                        if tidy_plan || args["action"] == "tidy_run" {
                            let owner = tidy::Owner {
                                profile,
                                held,
                                private_paths: self.search_private_paths(),
                                alias: effect.workspace(),
                                root,
                                work_id: effect.work_id().ok_or("TASK_NOT_ACTIVE")?,
                            };
                            return if tidy_plan {
                                owner.run(channel, tidy::limit(&args)?, &mut verify, &mut publication)
                            } else {
                                owner.apply(channel, tidy::apply::validate(&args)?, &mut verify)
                            };
                        }
                        if args.get("action").and_then(Value::as_str) == Some("push") {
                            return push::run(channel, effect.workspace(), root, effect.work_id(),
                                request_id, effect.clear_revision(), &mut verify);
                        }
                        if args.get("action").and_then(Value::as_str) == Some("commit") {
                            return commit::run(
                                channel, effect.workspace(), root, effect.work_id(),
                                request_id, effect.clear_revision(), &mut verify,
                            );
                        }
                        if args.get("action").and_then(Value::as_str) == Some("restore") {
                            return restore::run(channel, effect.workspace(), root, effect.work_id(), &mut verify);
                        }
                        if args.get("action").and_then(Value::as_str) == Some("draft_pr") {
                            return draft_pr::run(
                                channel, effect.workspace(), root, effect.work_id(),
                                request_id, effect.clear_revision(), &mut verify,
                            );
                        }
                        if args.get("action").and_then(Value::as_str) == Some("diff") {
                            let body = super::diff::run(
                                channel,
                                effect.workspace(),
                                root,
                                effect.work_id(),
                                selection.scope,
                                &args,
                            )?;
                            verify()?;
                            return Ok(body);
                        }
                        let review = channel.checkpoint_review(
                            effect.workspace(),
                            root,
                            effect.work_id(),
                            selection.scope,
                        )?;
                        observed = true;
                        verify()?;
                        let record = selection.issue(effect.workspace(), root, &review)?;
                        store::publish(profile, &record, &mut published, verify)?;
                        Ok(json!({"ok":true,"checkpointJson":record.response}))
                    },
                );
                if tidy_plan {
                    publication.outcome(result)
                } else {
                    outcome(result, published, observed)
                }
            }),
        }))
    }
}
