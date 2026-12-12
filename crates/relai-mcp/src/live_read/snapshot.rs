//! Whole configured Snapshot over the installed profile. Work's host remains
//! the only writer. Its Ready/Go scope and read claim also fence Snapshot.
use super::{
    LiveRead, LiveReadProfile, PreparePolicy, PreparedReadEffect, ReadPreparation, ReadTarget,
    WorkSettlementAck, profile::verify_work_read_handoff, workspace_arguments,
};
use crate::installed_action_protocol::{
    InstalledAction, InstalledPreparedAction, InstalledPreparedScope, WorkPhase,
};
use relai_read_action::InstalledExtensionPolicy;
use relai_snapshot::normal::{self, SnapshotAdmission, SnapshotRequest, SnapshotWorkspace};
use relai_work::read_authority::{ActiveWorkPolicy, ReadWorkError, admit_active_work};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

const STALE: &str = "TASK_HISTORY_UNAVAILABLE";
const NOT_READY: &str = "SNAPSHOT_UNAVAILABLE";

fn validate(args: &Map<String, Value>, alias: &str, _: bool) -> Result<(), &'static str> {
    if args.contains_key("root") {
        return Err("DIRECT_FILESYSTEM_SCOPE_CONFLICT");
    }
    SnapshotRequest::parse(alias, &workspace_arguments(args, alias))
        .map(|_| ())
        .map_err(|_| "INVALID_TOOL_ARGUMENTS")
}

// The lease is scheduling evidence, not Work authority. A changed row at
// the same plan revision must withhold data just like a revoked claim.
fn stamp(
    actor: &mut LiveRead<'_>,
    effect: &PreparedReadEffect,
    request_id: &str,
) -> Result<Option<(u64, String)>, &'static str> {
    let Some(id) = effect.work_id() else {
        return Ok(None);
    };
    let db = actor.work_db.as_deref_mut().ok_or(STALE)?;
    verify_work_read_handoff(db, id, request_id)?;
    let work = admit_active_work(
        db,
        id,
        &effect.fingerprint,
        ActiveWorkPolicy::Bound {
            selected_workspace: Some(effect.workspace()),
        },
    )
    .map_err(ReadWorkError::code)?;
    Ok(Some((
        work.updated_at_ms(),
        work.payload_sha256().to_owned(),
    )))
}

impl LiveReadProfile {
    pub fn prepare_installed_snapshot(
        self,
        args: Map<String, Value>,
        fingerprint: &str,
        aliases: BTreeSet<String>,
        connector: bool,
        bootstrap: bool,
    ) -> Result<InstalledAction, &'static str> {
        // Work.context has already entered its authorized workspace turn.
        // Its internal observation cannot start, bind, or settle another Work.
        if bootstrap {
            let full = args.get("includeFiles").and_then(Value::as_bool);
            if !args.get("workspace").is_some_and(Value::is_string)
                || args.keys().any(|key| {
                    !matches!(
                        key.as_str(),
                        "workspace" | "includeFiles" | "instructionPath" | "maxEntries"
                    )
                })
                || !matches!(
                    (full, args.get("maxEntries")),
                    (Some(true), None) | (Some(false), Some(Value::Number(_)))
                )
                || (full == Some(false) && args["maxEntries"].as_u64() != Some(64))
            {
                return Err("INVALID_TOOL_ARGUMENTS");
            }
        } else if args.contains_key("instructionPath")
            || args.contains_key("journalLimit")
            || args.get("maxEntries").is_some_and(|value| {
                !value
                    .as_f64()
                    .is_some_and(|limit| (1.0..=20_000.0).contains(&limit))
            })
        {
            return Err("INVALID_TOOL_ARGUMENTS");
        }
        let prepared = self.prepare_with_policy(
            &args,
            fingerprint,
            &aliases,
            connector,
            PreparePolicy {
                configured: validate,
                direct: None,
            },
        )?;
        match prepared {
            ReadPreparation::Ready(effect) => Ok(InstalledAction::Ready(
                self.snapshot_ready(aliases, effect, args, bootstrap),
            )),
            ReadPreparation::NeedsSettlement(pending) => Ok(InstalledAction::WorkScope {
                intent: pending.work_intent().clone(),
                settle: Box::new(move |receipt| {
                    let ack = serde_json::from_value::<WorkSettlementAck>(receipt)
                        .map_err(|_| "NATIVE_WORK_SETTLEMENT_UNAVAILABLE")?;
                    let effect = self.prepare_settled_read(pending, ack, &aliases)?;
                    Ok(self.snapshot_ready(aliases, effect, args, bootstrap))
                }),
            }),
        }
    }

    fn snapshot_ready(
        self,
        aliases: BTreeSet<String>,
        effect: PreparedReadEffect,
        args: Map<String, Value>,
        bootstrap: bool,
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
        let args = workspace_arguments(&args, effect.workspace());
        InstalledPreparedAction {
            scope,
            execute: Box::new(move |request_id, started| {
                let (answer, parked) = self.with_actor(
                    effect.work_id().is_some(),
                    &effect.fingerprint,
                    &aliases,
                    effect.connector,
                    |actor, config| {
                        let before = stamp(actor, &effect, request_id)?;
                        let active = effect.verify(actor, config, true)?;
                        started.started()?;
                        let answer = self.observe_snapshot(
                            &effect,
                            &args,
                            config,
                            active,
                            request_id,
                            started.snapshot_progress(),
                            bootstrap,
                        );
                        let still_active = effect.verify(actor, config, true)?;
                        if stamp(actor, &effect, request_id)? != before || (active && !still_active)
                        {
                            return Err(STALE);
                        }
                        answer
                    },
                )?;
                // Do not publish progress before all profile and Work postchecks.
                if let Some(parked) = parked {
                    started.park_snapshot(parked)?;
                }
                Ok(answer)
            }),
        }
    }

    fn observe_snapshot(
        &self,
        effect: &PreparedReadEffect,
        args: &Map<String, Value>,
        config: &Value,
        session_active: bool,
        request_id: &str,
        progress: Option<&str>,
        bootstrap: bool,
    ) -> Result<(Value, Option<String>), &'static str> {
        let ReadTarget::Configured { workspace, root } = &effect.target else {
            return Err("DIRECT_FILESYSTEM_SCOPE_CONFLICT");
        };
        let strings = |field: &str| {
            workspace.context[field]
                .as_array()
                .ok_or(NOT_READY)?
                .iter()
                .map(|value| value.as_str().map(str::to_owned).ok_or(NOT_READY))
                .collect::<Result<Vec<_>, _>>()
        };
        let (paths, state, skills) = self.snapshot_paths()?;
        root.with_snapshot_sources(&config["workspaces"][&workspace.alias], |source_roots| {
            let admission = SnapshotAdmission {
                paths,
                alias: workspace.alias.clone(),
                root: workspace.root.clone(),
                source_roots,
                snapshot_max_files: workspace.context["snapshotMaxFiles"]
                    .as_f64()
                    .ok_or(NOT_READY)?,
                session_active,
                trusted_budget_multiplier: config["trustedBudgetMultiplier"]
                    .as_f64()
                    .ok_or(NOT_READY)?,
                include_roots: strings("includeRoots")?,
                exclude_paths: strings("excludePaths")?,
                exclude_names: Vec::new(),
                state_dir: Some(state.clone()),
                user_skills_root: Some(skills),
                extension_policy: Some(InstalledExtensionPolicy::for_current_process(
                    state.join("extensions"),
                    env!("RELAI_MANIFEST_APPLICATION_VERSION"),
                )),
            };
            let admitted = SnapshotWorkspace::from_admission(admission).map_err(|_| NOT_READY)?;
            let identity = self.snapshot_identity(effect)?;
            let (body, parked) =
                normal::call_page(&admitted, args, &identity, request_id, progress)
                    .map_err(|_| NOT_READY)?;
            let answer = if effect.connector && !bootstrap {
                normal::compact(body).ok_or(NOT_READY)?
            } else {
                body
            };
            Ok((answer, parked))
        })
    }
}
