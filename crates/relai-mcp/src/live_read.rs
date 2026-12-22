//! Canonical live-profile configured and Work-scoped Read route. The active transport must
//! authenticate independently and supply the same already-open profile and
//! its normalized authorized workspace policy. No Node fallback is selected.
use relai_read_action::{
    ConfiguredReadRoot, DIRECT_ALIAS, DirectReadScope, RetainedSelection,
    profile_is_exclusive_to_service, read_profile_retained_output,
    validate_installed_skill_arguments,
};
use relai_work::read_authority::{
    ActiveWorkPolicy, Connection, ReadKind, ReadWorkError, admit_active_work, admit_read_work,
    fingerprint_valid,
};
use serde_json::{Map, Value, json};
use std::{collections::BTreeSet, fs::File, path::PathBuf};

mod artifact;
mod effect;
mod goal_status;
mod profile;
mod checkpoint;
#[cfg(target_os = "linux")]
pub(crate) use checkpoint::{push_plain_branch, push_safe_remote};
mod edit;
mod diff;
mod replay;
mod settlement;
mod snapshot;
mod context;
mod search;
mod work_history;
pub(super) use artifact::PREFIX as ARTIFACT_PREFIX;
pub use effect::PreparedReadEffect;
use effect::{ReadTarget, ReadWorkEffect};
pub use profile::{LiveReadProfile, open_live_profile};
pub use settlement::{PreparedRead, ReadPreparation, ReadStart, WorkSettlementAck};

fn requested_work(args: &Map<String, Value>) -> Result<Option<&str>, &'static str> {
    let work_id = args
        .get("work_id")
        .map(|v| {
            v.as_str()
                .map(relai_config_domain::config::trim)
                .ok_or("INVALID_TASK_INPUT")
        })
        .transpose()?
        .filter(|id| !id.is_empty());
    let independent = args
        .get("independent")
        .map(|v| v.as_bool().ok_or("INVALID_TASK_INPUT"))
        .transpose()?
        .unwrap_or(false);
    if independent && work_id.is_some() {
        return Err("TASK_SCOPE_CONFLICT");
    }
    Ok(work_id)
}

const DIRECT_CONFLICT: &str = "DIRECT_FILESYSTEM_SCOPE_CONFLICT";

fn selector<'a>(
    args: &'a Map<String, Value>,
    name: &str,
    invalid: &'static str,
) -> Result<Option<&'a str>, &'static str> {
    args.get(name)
        .map(|value| {
            value
                .as_str()
                .map(relai_config_domain::config::trim)
                .ok_or(invalid)
        })
        .transpose()
        .map(|value| value.filter(|text| !text.is_empty()))
}

fn direct_enabled(config: &Value) -> bool {
    config["projectAccess"]["directFilesystem"] == true
}

/// Borrowed from the running service's trusted transport and runtime profile.
/// Never build from an MCP request or use an opt-in copy as this authority.
pub struct LiveRead<'a> {
    pub profile: &'a File,
    /// None for any transport which did not independently admit host-wide
    /// direct Read. Names are private exclusions from the service owner only.
    pub direct_private_paths: Option<&'a [PathBuf]>,
    pub work_db: Option<&'a mut Connection>,
    pub principal_fingerprint: &'a str,
    /// Current aliases allowed by the native transport's authenticated
    /// capability policy. An empty set grants nothing. No wire arguments
    /// or Node admission values may populate this set.
    pub repository_read_aliases: &'a BTreeSet<String>,
    pub connector: bool,
}

/// Hooks for other installed read-only actions using the same owner,
/// settlement, and verified root. No validator or capability crosses the wire.
#[derive(Clone, Copy)]
pub(super) struct PreparePolicy {
    pub(super) configured: fn(&Map<String, Value>, &str, bool) -> Result<(), &'static str>,
    pub(super) direct: Option<fn(&Map<String, Value>, &DirectReadScope, bool) -> Result<(), &'static str>>,
}

impl LiveRead<'_> {
    /// The direct native entrypoint shares admission and effect ownership
    /// with the queued production adapter. No filesystem effect happens in
    /// prepare; the runtime supplies the permit separately.
    pub fn call(
        &mut self,
        args: &Map<String, Value>,
        config: &Value,
    ) -> Result<Value, &'static str> {
        self.prepare(args, config)?
            .execute(self, config, &mut || Ok(()), None)
    }

    pub(super) fn prepare(
        &mut self,
        args: &Map<String, Value>,
        config: &Value,
    ) -> Result<PreparedReadEffect, &'static str> {
        self.prepare_for(args, config, None)
    }

    fn prepare_for(
        &mut self,
        args: &Map<String, Value>,
        config: &Value,
        policy: Option<PreparePolicy>,
    ) -> Result<PreparedReadEffect, &'static str> {
        if !fingerprint_valid(self.principal_fingerprint) {
            return Err("AUTHORIZATION_DENIED");
        }
        if args.contains_key("taskProgress") {
            return Err("TASK_WORK_SETTLEMENT_REQUIRED");
        }
        let work_id = requested_work(args)?;
        let workspace_input = selector(args, "workspace", "WORKSPACE_ALIAS_INVALID")?;
        let root_input = selector(args, "root", "INVALID_TOOL_ARGUMENTS")?;
        if workspace_input.is_some() && root_input.is_some() {
            return Err(DIRECT_CONFLICT);
        }
        let allow_direct = direct_enabled(config) && policy.is_none_or(|p| p.direct.is_some());
        if workspace_input.is_none() && work_id.is_none() && allow_direct {
            if args.contains_key("skill") {
                validate_installed_skill_arguments(args, None, true)?;
            }
            let scope = self.admit_direct(args)?;
            self.validate_scoped_direct(&scope, args, policy)?;
            return PreparedReadEffect::new(args, ReadTarget::Direct(scope), None, self, config);
        }
        let requested = workspace_input
            .map(|input| {
                crate::workspace::resolve(config, input).map_err(|_| "WORKSPACE_NOT_CONFIGURED")
            })
            .transpose()?;
        if requested
            .as_ref()
            .is_some_and(|workspace| !self.repository_read_aliases.contains(&workspace.alias))
        {
            return Err("AUTHORIZATION_DENIED");
        }
        let kind = read_kind(args);
        let scope = if let Some(id) = work_id {
            let history = self
                .work_db
                .as_deref_mut()
                .ok_or("TASK_HISTORY_UNAVAILABLE")?;
            match admit_read_work(
                history,
                id,
                self.principal_fingerprint,
                requested.as_ref().map(|w| w.alias.as_str()),
                kind,
            ) {
                Ok(scope) => Some(scope),
                Err(ReadWorkError::WorkspaceBindingRequired)
                    if requested.is_none() && allow_direct =>
                {
                    let owned = admit_active_work(
                        history,
                        id,
                        self.principal_fingerprint,
                        ActiveWorkPolicy::Unbound,
                    )
                    .map_err(ReadWorkError::code)?;
                    let scope = self.admit_direct(args)?;
                    self.validate_scoped_direct(&scope, args, policy)?;
                    return PreparedReadEffect::new(
                        args,
                        ReadTarget::Direct(scope),
                        Some(ReadWorkEffect::active(&owned, kind)),
                        self,
                        config,
                    );
                }
                Err(fault) => return Err(fault.code()),
            }
        } else {
            None
        };
        if scope.is_some() && root_input.is_some() {
            return Err(DIRECT_CONFLICT);
        }
        let scoped_alias = scope.as_ref().map(|scope| scope.workspace());
        if scoped_alias.is_some_and(|alias| !self.repository_read_aliases.contains(alias)) {
            return Err("AUTHORIZATION_DENIED");
        }
        let workspace = match (requested, scoped_alias) {
            (Some(workspace), Some(alias)) if workspace.alias != alias => {
                return Err("TASK_OWNERSHIP_MISMATCH");
            }
            (Some(workspace), _) => workspace,
            (None, Some(alias)) => {
                crate::workspace::resolve(config, alias).map_err(|_| "WORKSPACE_NOT_CONFIGURED")?
            }
            (None, None) => return Err("WORKSPACE_INPUT_OMITTED"),
        };
        if let Some(policy) = policy {
            (policy.configured)(args, &workspace.alias, self.connector)?;
        }
        let target = ReadTarget::configured(workspace, config, self.profile)?;
        PreparedReadEffect::new(
            args,
            target,
            scope.as_ref().map(ReadWorkEffect::bound),
            self,
            config,
        )
    }

    fn admit_direct(&self, args: &Map<String, Value>) -> Result<DirectReadScope, &'static str> {
        DirectReadScope::admit(
            args,
            self.profile,
            self.direct_private_paths.ok_or("AUTHORIZATION_DENIED")?,
        )
    }

    fn call_direct(
        &self,
        scope: &DirectReadScope,
        args: &Map<String, Value>,
        config: &Value,
        work_id: Option<&str>,
    ) -> Result<Value, &'static str> {
        if !direct_enabled(config) || self.direct_private_paths.is_none() {
            return Err("AUTHORIZATION_DENIED");
        }
        scope.verify(self.profile)?;
        let normalized = workspace_arguments(args, DIRECT_ALIAS);
        let body = if args.contains_key("outputRef") {
            self.call_retained(&normalized, config, DIRECT_ALIAS, work_id)
        } else if args.contains_key("skill") {
            scope.read_named_skill(
                &normalized,
                self.profile,
                env!("RELAI_MANIFEST_APPLICATION_VERSION"),
            )
        } else {
            scope.read_text(&normalized, self.profile, self.connector)
        }?;
        scope.verify(self.profile)?;
        Ok(body)
    }

    fn validate_scoped_direct(
        &self,
        scope: &DirectReadScope,
        args: &Map<String, Value>,
        policy: Option<PreparePolicy>,
    ) -> Result<(), &'static str> {
        if let Some(policy) = policy {
            return policy.direct.ok_or("AUTHORIZATION_DENIED")?(args, scope, self.connector);
        }
        let normalized = workspace_arguments(args, DIRECT_ALIAS);
        if args.contains_key("outputRef") {
            retained_selection(&normalized, self.connector).map(|_| ())
        } else if args.contains_key("skill") {
            validate_installed_skill_arguments(&normalized, Some(DIRECT_ALIAS), true)
        } else {
            scope.check_text_arguments(&normalized, self.connector)
        }
    }

    fn call_admitted_body(
        &self,
        args: &Map<String, Value>,
        config: &Value,
        workspace: &crate::workspace::Workspace,
        root: &ConfiguredReadRoot,
        work_id: Option<&str>,
        default_read_multiplier: usize,
        configured_private_paths: Option<&[PathBuf]>,
    ) -> Result<Value, &'static str> {
        if args.get("asResource") == Some(&Value::Bool(true)) {
            return artifact::issue(
                args,
                config,
                workspace,
                root,
                self.profile,
                self.principal_fingerprint,
                configured_private_paths,
            );
        }
        if args.contains_key("skill") {
            return root.read_named_skill(
                &workspace_arguments(args, &workspace.alias),
                &workspace.alias,
                self.profile,
                env!("RELAI_MANIFEST_APPLICATION_VERSION"),
            );
        }
        if !args.contains_key("outputRef") {
            let mut ordinary = workspace_arguments(args, &workspace.alias);
            if default_read_multiplier > 1 && !ordinary.contains_key("maxBytes") {
                let default = relai_read_action::configured_default_read_bytes(self.connector);
                ordinary.insert("maxBytes".into(), json!(default * default_read_multiplier));
            }
            return root.read_text(
                &ordinary,
                &workspace.alias,
                &config["workspaces"][&workspace.alias],
                self.profile,
                self.connector,
                configured_private_paths,
            );
        }
        self.call_retained(args, config, &workspace.alias, work_id)
    }

    fn call_retained(
        &self,
        args: &Map<String, Value>,
        config: &Value,
        alias: &str,
        work_id: Option<&str>,
    ) -> Result<Value, &'static str> {
        let (reference, max, selection) = retained_selection(args, self.connector)?;
        // Work custody supplies the verified Work ID. Independent output
        // uses the installed namespace of the current authenticated principal
        // and configured alias. No request can furnish a shelf key.
        let independent_owner;
        let owner = match work_id {
            Some(id) => id,
            None => {
                independent_owner = format!(
                    "workspace:{}:principal:{}",
                    alias, self.principal_fingerprint
                );
                &independent_owner
            }
        };
        if !profile_is_exclusive_to_service(config, self.profile) {
            return Err("Retained output unavailable.");
        }
        let body =
            read_profile_retained_output(self.profile, owner, alias, reference, max, selection)?;
        if !profile_is_exclusive_to_service(config, self.profile) {
            return Err("Retained output unavailable.");
        }
        let count = body["returnedCount"].as_u64().unwrap_or(0);
        Ok(
            json!({"isError":false,"content":[{"type":"text","text":format!("Read {count} item(s).") }],
            "structuredContent":body}),
        )
    }

    pub(super) fn read_resource(
        &self,
        uri: &str,
        config: &Value,
        configured_private_paths: Option<&[PathBuf]>,
    ) -> Result<Value, &'static str> {
        if !fingerprint_valid(self.principal_fingerprint) {
            return Err("AUTHORIZATION_DENIED");
        }
        artifact::redeem(
            uri,
            config,
            self.profile,
            self.principal_fingerprint,
            self.repository_read_aliases,
            configured_private_paths,
        )
    }
}

fn read_kind(args: &Map<String, Value>) -> ReadKind {
    // Terminal Work only retains a real output reference, never an ordinary
    // file/skill/direct/artifact call with a second, conflicting field.
    let retained = args
        .get("outputRef")
        .and_then(Value::as_str)
        .map(relai_config_domain::config::trim)
        .is_some_and(relai_read_action::valid_retained_output_ref)
        && !["paths", "ranges", "skill", "root"]
            .iter()
            .any(|key| args.contains_key(*key))
        && args.get("asResource") != Some(&Value::Bool(true));
    if retained {
        ReadKind::RetainedOutput
    } else {
        ReadKind::Ordinary
    }
}

fn workspace_arguments(args: &Map<String, Value>, alias: &str) -> Map<String, Value> {
    let mut ordinary = args.clone();
    ordinary.remove("work_id");
    ordinary.remove("independent");
    ordinary.remove("taskProgress");
    ordinary.remove("root");
    ordinary.insert("workspace".into(), json!(alias));
    ordinary
}

fn validate_before_work_change(
    args: &Map<String, Value>,
    alias: &str,
    connector: bool,
) -> Result<(), &'static str> {
    if selector(args, "root", "INVALID_TOOL_ARGUMENTS")?.is_some() {
        return Err(DIRECT_CONFLICT);
    }
    if args.get("asResource") == Some(&Value::Bool(true)) {
        artifact::target(args).map(|_| ())
    } else if args.contains_key("outputRef") {
        retained_selection(args, connector).map(|_| ())
    } else if args.contains_key("skill") {
        // Work admission and the selected workspace are already checked.
        // Validate the same action arguments the named effect will receive.
        validate_installed_skill_arguments(&workspace_arguments(args, alias), Some(alias), false)
    } else {
        relai_read_action::check_configured_arguments(
            &workspace_arguments(args, alias),
            alias,
            connector,
        )
    }
}

fn retained_selection(
    args: &Map<String, Value>,
    connector: bool,
) -> Result<(&str, usize, RetainedSelection), &'static str> {
    if args.keys().any(|k| {
        !matches!(
            k.as_str(),
            "workspace"
                | "work_id"
                | "independent"
                | "outputRef"
                | "byteOffset"
                | "maxBytes"
                | "startLine"
                | "endLine"
                | "guidanceMode"
                | "asResource"
                | "maxEntries"
        )
    }) || args.get("asResource").is_some_and(|v| *v != false)
    {
        return Err("INVALID_TASK_INPUT");
    }
    let reference = args
        .get("outputRef")
        .ok_or("INVALID_TASK_INPUT")?
        .as_str()
        .map(relai_config_domain::config::trim)
        .filter(|reference| relai_read_action::valid_retained_output_ref(reference))
        .ok_or("INVALID_TASK_INPUT")?;
    let number = |name, limit| {
        args.get(name)
            .map(|v| {
                v.as_f64()
                    .filter(|n| (0.0..=limit).contains(n) && n.fract() == 0.0)
                    .map(|n| n as u64)
                    .ok_or("INVALID_TASK_INPUT")
            })
            .transpose()
    };
    let start = number("startLine", 10_000_000.0)?;
    let end = number("endLine", 10_000_000.0)?;
    if start == Some(0) || end == Some(0) || matches!((start, end), (Some(a), Some(b)) if a > b) {
        return Err("INVALID_TASK_INPUT");
    }
    let selection = if let Some(offset) = number("byteOffset", 9_007_199_254_740_991.0)? {
        if start.is_some() || end.is_some() {
            return Err("INVALID_TASK_INPUT");
        }
        RetainedSelection::Bytes { offset }
    } else {
        RetainedSelection::Lines {
            start: start.or_else(|| end.map(|_| 1)),
            end,
        }
    };
    let max = match args.get("maxBytes") {
        None if connector => 128 * 1024,
        None => 1024 * 1024,
        Some(v) => v
            .as_f64()
            .filter(|n| (1000.0..=10_485_760.0).contains(n))
            .ok_or("INVALID_TASK_INPUT")? as usize,
    };
    Ok((reference, max, selection))
}
