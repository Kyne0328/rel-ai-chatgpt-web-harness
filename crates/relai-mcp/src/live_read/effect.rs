//! A native Read admitted before the existing installed Work/activity queue.
//! The queue observes only the verified alias and Work phase; its permit does
//! not select a file, change authority, or re-use a completed action.
use super::{LiveRead, direct_enabled};
use crate::workspace::{self, Workspace};
use relai_read_action::{ConfiguredReadRoot, DIRECT_ALIAS, DirectReadScope};
use relai_work::read_authority::{
    ActiveWorkOwner, ActiveWorkPolicy, AuthorizedWorkRead, ReadKind, ReadWorkError,
    admit_active_work, admit_read_work, admit_read_work_with_current_session,
};
use serde_json::{Map, Value};
use std::{fs::File, os::unix::fs::MetadataExt, path::PathBuf};

const STALE: &str = "TASK_HISTORY_UNAVAILABLE";

// The lease is scheduling evidence, not Work authority. A changed row at
// the same plan revision must withhold data just like a revoked claim.
pub(super) fn leased_work_stamp(
    actor: &mut LiveRead<'_>,
    effect: &PreparedReadEffect,
    request_id: &str,
) -> Result<Option<(u64, String)>, &'static str> {
    let Some(id) = effect.work_id() else {
        return Ok(None);
    };
    let db = actor.work_db.as_deref_mut().ok_or(STALE)?;
    super::profile::verify_work_read_handoff(db, id, request_id)?;
    let work = admit_active_work(
        db,
        id,
        &effect.fingerprint,
        match &effect.target {
            ReadTarget::Direct(_) => ActiveWorkPolicy::Unbound,
            ReadTarget::Configured { .. } => ActiveWorkPolicy::Bound {
                selected_workspace: Some(effect.workspace()),
            },
        },
    )
    .map_err(ReadWorkError::code)?;
    Ok(Some((
        work.updated_at_ms(),
        work.payload_sha256().to_owned(),
    )))
}

pub(super) enum ReadTarget {
    Configured {
        workspace: Workspace,
        root: ConfiguredReadRoot,
    },
    Direct(DirectReadScope),
}

impl ReadTarget {
    pub(super) fn configured(
        workspace: Workspace,
        config: &Value,
        profile: &File,
    ) -> Result<Self, &'static str> {
        let root = ConfiguredReadRoot::admit(
            &config["workspaces"][&workspace.alias],
            &workspace.root,
            profile,
        )?;
        Ok(Self::Configured { workspace, root })
    }

    fn alias(&self) -> &str {
        match self {
            Self::Configured { workspace, .. } => &workspace.alias,
            Self::Direct(_) => DIRECT_ALIAS,
        }
    }

    pub(super) fn verify(&self, actor: &LiveRead<'_>, config: &Value) -> Result<(), &'static str> {
        match self {
            Self::Configured { workspace, root } => {
                if !actor.repository_read_aliases.contains(&workspace.alias) {
                    return Err("AUTHORIZATION_DENIED");
                }
                let named = workspace::resolve(config, &workspace.alias)
                    .map_err(|_| "WORKSPACE_NOT_CONFIGURED")?;
                if named.alias != workspace.alias || named.root != workspace.root {
                    return Err("WORKSPACE_NOT_CONFIGURED");
                }
                root.verify(actor.profile)
            }
            Self::Direct(scope) => {
                if !direct_enabled(config) || actor.direct_private_paths.is_none() {
                    return Err("AUTHORIZATION_DENIED");
                }
                scope.verify(actor.profile)
            }
        }
    }
}

pub(super) struct ReadWorkEffect {
    id: String,
    clear_revision: u64,
    terminal: bool,
    plan: Option<Value>,
    kind: ReadKind,
}

impl ReadWorkEffect {
    pub(super) fn bound(row: &AuthorizedWorkRead) -> Self {
        Self {
            id: row.work_id().to_owned(),
            clear_revision: row.clear_revision(),
            terminal: row.is_terminal(),
            plan: row.plan().cloned(),
            kind: row.kind(),
        }
    }

    pub(super) fn active(row: &ActiveWorkOwner, kind: ReadKind) -> Self {
        Self {
            id: row.work_id().to_owned(),
            clear_revision: row.clear_revision(),
            terminal: false,
            plan: row.plan().cloned(),
            kind,
        }
    }
}

/// Single-use native continuation. No decoding or root/digest/plan getter
/// exists. A frame only carries the four immutable scheduling fields below.
pub struct PreparedReadEffect {
    pub(super) target: ReadTarget,
    work: Option<ReadWorkEffect>,
    args: Map<String, Value>,
    profile_identity: (u64, u64),
    pub(super) fingerprint: String,
    pub(super) connector: bool,
}

fn identity(profile: &File) -> Result<(u64, u64), &'static str> {
    let info = profile
        .metadata()
        .map_err(|_| "Configured Read profile unavailable.")?;
    if !info.is_dir() {
        return Err("Configured Read profile unavailable.");
    }
    Ok((info.dev(), info.ino()))
}

impl PreparedReadEffect {
    pub(super) fn new(
        args: &Map<String, Value>,
        target: ReadTarget,
        work: Option<ReadWorkEffect>,
        actor: &LiveRead<'_>,
        config: &Value,
    ) -> Result<Self, &'static str> {
        target.verify(actor, config)?;
        Ok(Self {
            target,
            work,
            args: args.clone(),
            profile_identity: identity(actor.profile)?,
            fingerprint: actor.principal_fingerprint.to_owned(),
            connector: actor.connector,
        })
    }

    pub fn workspace(&self) -> &str {
        self.target.alias()
    }

    pub fn work_id(&self) -> Option<&str> {
        self.work.as_ref().map(|work| work.id.as_str())
    }

    pub fn is_terminal_reference(&self) -> bool {
        self.work.as_ref().is_some_and(|work| work.terminal)
    }

    pub fn clear_revision(&self) -> Option<u64> {
        self.work.as_ref().map(|work| work.clear_revision)
    }

    pub(super) fn verify(
        &self,
        actor: &mut LiveRead<'_>,
        config: &Value,
        observe_session: bool,
    ) -> Result<bool, &'static str> {
        if self.profile_identity != identity(actor.profile)?
            || self.fingerprint != actor.principal_fingerprint
            || self.connector != actor.connector
        {
            return Err("AUTHORIZATION_DENIED");
        }
        self.target.verify(actor, config)?;
        let Some(accepted) = &self.work else {
            return Ok(false);
        };
        let history = actor.work_db.as_deref_mut().ok_or(STALE)?;
        match &self.target {
            ReadTarget::Configured { workspace, .. } => {
                let (current, session_active) = if observe_session {
                    admit_read_work_with_current_session(
                        history, &accepted.id, &self.fingerprint, &workspace.alias,
                    )
                } else {
                    admit_read_work(
                        history, &accepted.id, &self.fingerprint, Some(&workspace.alias), accepted.kind,
                    )
                    .map(|scope| (scope, false))
                }
                .map_err(ReadWorkError::code)?;
                if current.workspace() != workspace.alias
                    || current.clear_revision() != accepted.clear_revision
                    || current.is_terminal() != accepted.terminal
                    || current.plan() != accepted.plan.as_ref()
                {
                    return Err(STALE);
                }
                Ok(session_active)
            }
            ReadTarget::Direct(_) => {
                let current = admit_active_work(
                    history,
                    &accepted.id,
                    &self.fingerprint,
                    ActiveWorkPolicy::Unbound,
                )
                .map_err(ReadWorkError::code)?;
                if accepted.terminal
                    || current.clear_revision() != accepted.clear_revision
                    || current.plan() != accepted.plan.as_ref()
                {
                    return Err(STALE);
                }
                Ok(false)
            }
        }
    }

    pub(super) fn execute(
        self,
        actor: &mut LiveRead<'_>,
        config: &Value,
        on_effect: &mut dyn FnMut() -> Result<(), &'static str>,
        configured_private_paths: Option<&[PathBuf]>,
    ) -> Result<Value, &'static str> {
        // This is the owner's normalized setting, not an argument or an
        // inferred one-policy workspace session. Only exact already-bound
        // ordinary text Reads can use it; the action planner owns byte caps.
        let multiplier = config["trustedBudgetMultiplier"]
            .as_u64()
            .filter(|value| (1..=10).contains(value))
            .unwrap_or(1) as usize;
        let observe_session = multiplier > 1
            && matches!(&self.target, ReadTarget::Configured { .. })
            && self.work.as_ref().is_some_and(|work| !work.terminal && work.kind == ReadKind::Ordinary)
            && !["maxBytes", "skill", "outputRef"].iter().any(|key| self.args.contains_key(*key))
            && self.args.get("asResource") != Some(&Value::Bool(true));
        let session_active = self.verify(actor, config, observe_session)?;
        on_effect()?;
        let result = match &self.target {
            ReadTarget::Configured { workspace, root } => {
                actor.call_admitted_body(
                    &self.args, config, workspace, root, self.work_id(),
                    if session_active { multiplier } else { 1 },
                    configured_private_paths,
                )
            }
            ReadTarget::Direct(scope) => {
                actor.call_direct(scope, &self.args, config, self.work_id())
            }
        }?;
        // A present pending transition, expired/cleared Work, a changed owner
        // or plan, or a replaced root invalidates even a completed byte read.
        // Benign generic activity may have changed the row's stamp.
        let session_current = self.verify(actor, config, observe_session)?;
        if session_active && !session_current {
            return Err(STALE);
        }
        Ok(result)
    }
}
