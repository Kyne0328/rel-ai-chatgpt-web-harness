//! The one Read-specific continuation for an explicit Work scope change.
//! The existing Work owner is the sole writer. Rust owns the decision and
//! retains the original operation until the exact durable result is re-admitted.
use super::{
    DIRECT_CONFLICT, LiveRead, LiveReadProfile, PreparedReadEffect, ReadTarget, ReadWorkEffect,
    direct_enabled, read_kind, requested_work, selector, validate_before_work_change,
};
use crate::workspace;
use relai_read_action::profile_is_exclusive_to_service;
use relai_work::{
    domain::InlineWorkProgress,
    read_authority::{
        ActiveWorkPolicy, LiveReadHistory, ReadWorkError, admit_active_work, fingerprint_valid,
    },
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

const STALE: &str = "TASK_HISTORY_UNAVAILABLE";
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

pub enum ReadStart {
    Complete(Value),
    NeedsSettlement(PreparedRead),
}

/// Native admission can finish scheduling directly or require a matched
/// Work mutation first. Neither branch has begun the Read effect.
pub enum ReadPreparation {
    Ready(PreparedReadEffect),
    NeedsSettlement(PreparedRead),
}

/// A matching receipt is a cue to re-read authority, not authority itself.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkSettlementAck {
    clear_revision: u64,
    updated_at_ms: u64,
    payload_sha256: String,
    plan_revision: u64,
}

impl WorkSettlementAck {
    pub(crate) fn clear_revision(&self) -> u64 {
        self.clear_revision
    }
    pub(crate) fn updated_at_ms(&self) -> u64 {
        self.updated_at_ms
    }
    pub(crate) fn payload_sha256(&self) -> &str {
        &self.payload_sha256
    }
    pub(crate) fn plan_revision(&self) -> u64 {
        self.plan_revision
    }
}

/// Retain this only on the same accepted native operation/connection. No
/// decoder exists; the caller cannot manufacture a continuation from a frame.
pub struct PreparedRead {
    args: Map<String, Value>,
    fingerprint: String,
    connector: bool,
    intent: Value,
    work_id: String,
    alias: String,
    target: ReadTarget,
    updated_at_ms: u64,
    clear_revision: u64,
    payload_sha256: String,
    expected_plan: Option<Value>,
    must_commit: bool,
}

impl PreparedRead {
    pub fn work_intent(&self) -> &Value {
        &self.intent
    }
}

impl LiveReadProfile {
    /// Synchronous native callers use the same prepared operation as the
    /// installed queue lane. The public installed caller uses prepare_read.
    pub fn begin_read(
        &self,
        args: &Map<String, Value>,
        fingerprint: &str,
        aliases: &BTreeSet<String>,
        connector: bool,
    ) -> Result<ReadStart, &'static str> {
        match self.prepare_read(args, fingerprint, aliases, connector)? {
            ReadPreparation::Ready(effect) => self
                .execute_prepared_read(effect, aliases, &mut || Ok(()))
                .map(ReadStart::Complete),
            ReadPreparation::NeedsSettlement(intent) => Ok(ReadStart::NeedsSettlement(intent)),
        }
    }

    /// Used by the normal installed private action frame before Ready/Go.
    pub fn prepare_read(
        &self,
        args: &Map<String, Value>,
        fingerprint: &str,
        aliases: &BTreeSet<String>,
        connector: bool,
    ) -> Result<ReadPreparation, &'static str> {
        self.prepare_scheduled(args, fingerprint, aliases, connector, None)
    }

    pub(super) fn prepare_with_policy(
        &self,
        args: &Map<String, Value>,
        fingerprint: &str,
        aliases: &BTreeSet<String>,
        connector: bool,
        policy: super::PreparePolicy,
    ) -> Result<ReadPreparation, &'static str> {
        self.prepare_scheduled(args, fingerprint, aliases, connector, Some(policy))
    }

    fn prepare_scheduled(
        &self,
        args: &Map<String, Value>,
        fingerprint: &str,
        aliases: &BTreeSet<String>,
        connector: bool,
        validation: Option<super::PreparePolicy>,
    ) -> Result<ReadPreparation, &'static str> {
        if !fingerprint_valid(fingerprint) {
            return Err("AUTHORIZATION_DENIED");
        }
        let update = args
            .get("taskProgress")
            .map(InlineWorkProgress::parse)
            .transpose()
            .map_err(|fault| fault.code())?;
        if update.is_none() {
            match self.prepare_effect(args, fingerprint, aliases, connector, validation) {
                Err("WORKSPACE_BINDING_REQUIRED") => (),
                answer => return answer.map(ReadPreparation::Ready),
            }
        }
        let work_id = requested_work(args)?.ok_or("TASK_ID_REQUIRED")?;
        let mut read_args = args.clone();
        read_args.remove("taskProgress");
        self.with_verified_state(|profile, state, config| {
            if !profile_is_exclusive_to_service(config, profile) {
                return Err(STALE);
            }
            let workspace_input = selector(args, "workspace", "WORKSPACE_ALIAS_INVALID")?;
            let root_input = selector(args, "root", "INVALID_TOOL_ARGUMENTS")?;
            if workspace_input.is_some() && root_input.is_some() {
                return Err(DIRECT_CONFLICT);
            }
            let explicit = workspace_input.map(|input| {
                let selected = workspace::resolve(config, input)
                    .map_err(|_| "WORKSPACE_NOT_CONFIGURED")?;
                if !aliases.contains(&selected.alias) {
                    return Err("AUTHORIZATION_DENIED");
                }
                Ok(selected.alias)
            }).transpose()?;
            let policy = explicit.as_deref().map_or(
                ActiveWorkPolicy::Bound { selected_workspace: None },
                |selected_workspace| ActiveWorkPolicy::FirstBind { selected_workspace },
            );
            let mut history = LiveReadHistory::open(profile, state)?;
            let (work, direct) = match admit_active_work(history.connection(), work_id, fingerprint, policy) {
                Ok(work) => (work, None),
                Err(ReadWorkError::WorkspaceBindingRequired)
                    if explicit.is_none() && direct_enabled(config) && update.is_some()
                        && validation.is_none_or(|policy| policy.direct.is_some()) =>
                {
                    let work = admit_active_work(history.connection(), work_id, fingerprint,
                        ActiveWorkPolicy::Unbound).map_err(ReadWorkError::code)?;
                    let actor = LiveRead {
                        profile,
                        direct_private_paths: self.direct_private_paths(),
                        work_db: None,
                        principal_fingerprint: fingerprint,
                        repository_read_aliases: aliases,
                        connector,
                    };
                    let scope = actor.admit_direct(&read_args)?;
                    actor.validate_scoped_direct(&scope, &read_args, validation)?;
                    (work, Some(scope))
                }
                Err(fault) => return Err(fault.code()),
            };
            let (alias, target) = if let Some(scope) = direct {
                // Preserve the actual unbound Work row. The display alias
                // belongs only to the direct filesystem action result.
                (String::new(), ReadTarget::Direct(scope))
            } else {
                if !aliases.contains(work.workspace()) {
                    return Err("AUTHORIZATION_DENIED");
                }
                let selected = workspace::resolve(config, work.workspace())
                    .map_err(|_| "WORKSPACE_NOT_CONFIGURED")?;
                if selected.alias != work.workspace() {
                    return Err("TASK_OWNERSHIP_MISMATCH");
                }
                let validate = validation.map_or(validate_before_work_change as _, |p| p.configured);
                validate(&read_args, &selected.alias, connector)?;
                let alias = selected.alias.clone();
                (alias, ReadTarget::configured(selected, config, profile)?)
            };
            let expected_plan = update.as_ref().map(|patch| {
                patch.expected_plan(work.plan().ok_or("TASK_PLAN_REQUIRED")?)
                    .map_err(|fault| fault.code())
            }).transpose()?.or_else(|| work.plan().cloned());
            let must_commit = (!alias.is_empty() && work.previous_workspace().is_none())
                || expected_plan.as_ref() != work.plan();
            let mut intent = json!({
                "workId":work.work_id(), "principalFingerprint":work.principal_fingerprint(),
                "updatedAtMs":work.updated_at_ms(), "clearRevision":work.clear_revision(),
                "payloadSha256":work.payload_sha256(), "previousWorkspace":work.previous_workspace(),
                "targetAlias":alias
            });
            if let Some(update) = update {
                intent["taskProgress"] = update.writer_patch();
            }
            history.verify(profile)?;
            Ok(ReadPreparation::NeedsSettlement(PreparedRead {
                args: read_args,
                fingerprint: fingerprint.to_owned(),
                connector,
                intent,
                work_id: work.work_id().to_owned(),
                alias,
                target,
                updated_at_ms: work.updated_at_ms(),
                clear_revision: work.clear_revision(),
                payload_sha256: work.payload_sha256().to_owned(),
                expected_plan,
                must_commit,
            }))
        })
    }

    /// Exact native callers use the same one-shot admitted action.
    pub fn finish_read(
        &self,
        pending: PreparedRead,
        ack: WorkSettlementAck,
        aliases: &BTreeSet<String>,
    ) -> Result<Value, &'static str> {
        let effect = self.prepare_settled_read(pending, ack, aliases)?;
        self.execute_prepared_read(effect, aliases, &mut || Ok(()))
    }

    /// Confirm the exact committed mutation before the scheduler sees Ready.
    /// The resulting effect retains the same root and has not opened file
    /// content. The queue permit cannot substitute another Work or target.
    pub fn prepare_settled_read(
        &self,
        pending: PreparedRead,
        ack: WorkSettlementAck,
        aliases: &BTreeSet<String>,
    ) -> Result<PreparedReadEffect, &'static str> {
        let plan_revision = pending
            .expected_plan
            .as_ref()
            .and_then(|plan| plan["revision"].as_u64())
            .unwrap_or(0);
        if ack.clear_revision() != pending.clear_revision
            || ack.plan_revision() != plan_revision
            || !(1..=MAX_SAFE_INTEGER).contains(&ack.updated_at_ms())
            || ack.payload_sha256().len() != 64
            || !ack
                .payload_sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || ack.updated_at_ms() < pending.updated_at_ms
            || (pending.must_commit
                && (ack.updated_at_ms() == pending.updated_at_ms
                    || ack.payload_sha256() == pending.payload_sha256))
            || (!pending.must_commit
                && (ack.updated_at_ms() != pending.updated_at_ms
                    || ack.payload_sha256() != pending.payload_sha256))
        {
            return Err(STALE);
        }
        self.with_verified_state(|profile, state, config| {
            if !profile_is_exclusive_to_service(config, profile) {
                return Err(STALE);
            }
            let policy = if matches!(&pending.target, ReadTarget::Direct(_)) {
                ActiveWorkPolicy::Unbound
            } else {
                ActiveWorkPolicy::Bound {
                    selected_workspace: Some(&pending.alias),
                }
            };
            let mut history = LiveReadHistory::open(profile, state)?;
            let work = admit_active_work(
                history.connection(),
                &pending.work_id,
                &pending.fingerprint,
                policy,
            )
            .map_err(ReadWorkError::code)?;
            if work.updated_at_ms() != ack.updated_at_ms()
                || work.clear_revision() != ack.clear_revision()
                || work.payload_sha256() != ack.payload_sha256()
                || work.plan() != pending.expected_plan.as_ref()
            {
                return Err(STALE);
            }
            let actor = LiveRead {
                profile,
                direct_private_paths: self.direct_private_paths(),
                work_db: None,
                principal_fingerprint: &pending.fingerprint,
                repository_read_aliases: aliases,
                connector: pending.connector,
            };
            history.verify(profile)?;
            PreparedReadEffect::new(
                &pending.args,
                pending.target,
                Some(ReadWorkEffect::active(&work, read_kind(&pending.args))),
                &actor,
                config,
            )
        })
    }
}
