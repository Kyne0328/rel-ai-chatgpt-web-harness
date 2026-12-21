//! Native live Read profile admission. The launcher's already-selected config
//! name and actual owner-owned profile, not the action or any bridge frame,
//! select the config and the stock durable history. Both are checked again
//! before releasing a result.
use super::{LiveRead, PreparedReadEffect, requested_work};
use relai_config_domain::{
    ConfigLocation, lexical_absolute,
    storage::{Slot, Snapshot, c_name, open_directory, read_slot, verify_snapshot},
};
use relai_read_action::profile_is_exclusive_to_service;
use relai_work::read_authority::{Connection, LiveReadHistory, fingerprint_valid};
use serde_json::{Map, Value};
use std::{
    collections::BTreeSet, ffi::CString, fs::File, os::unix::fs::MetadataExt, path::PathBuf,
};

const NOT_READY: &str = "Configured Read profile unavailable.";
const HISTORY: &str = "TASK_HISTORY_UNAVAILABLE";
const HANDOFF: &str = "NATIVE_WORK_HANDOFF_UNAVAILABLE";

/// This claim is scheduling custody, not Work authorization. Admission still
/// checks the sealed Work, principal, plan, clear revision, and live profile.
/// The installed parent acquires it after settlement and holds it through
/// final response delivery. Rust deliberately keeps this connection read-only.
pub(super) fn verify_work_read_handoff(db: &Connection, work_id: &str, token: &str) -> Result<(), &'static str> {
    let bytes = token.as_bytes();
    if bytes.len() != 36
        || bytes[14] != b'4'
        || !matches!(bytes[19], b'8' | b'9' | b'a' | b'b')
        || !bytes.iter().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                *byte == b'-'
            } else {
                byte.is_ascii_digit() || matches!(*byte, b'a'..=b'f')
            }
        })
    {
        return Err(HANDOFF);
    }
    let held: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM work_read_handoff_leases_v1
             WHERE work_id=?1 AND token=?2)",
            [work_id, token],
            |row| row.get(0),
        )
        .map_err(|_| HANDOFF)?;
    held.then_some(()).ok_or(HANDOFF)
}

struct OwnedDirectory {
    path: PathBuf,
    file: File,
}

impl OwnedDirectory {
    fn open(path: PathBuf) -> Result<Self, &'static str> {
        let file = open_directory(&path).map_err(|_| NOT_READY)?;
        Ok(Self { path, file })
    }

    fn verify(&self) -> Result<File, &'static str> {
        let current = open_directory(&self.path).map_err(|_| NOT_READY)?;
        let held = self.file.metadata().map_err(|_| NOT_READY)?;
        let named = current.metadata().map_err(|_| NOT_READY)?;
        if (held.dev(), held.ino()) != (named.dev(), named.ino()) {
            return Err(NOT_READY);
        }
        Ok(current)
    }
}

pub struct LiveReadProfile {
    config_dir: OwnedDirectory,
    config_name: CString,
    config_file: Snapshot,
    config: Value,
    state: OwnedDirectory,
    direct_permissions: bool,
    private_paths: Vec<PathBuf>,
    home: PathBuf,
    audit: Option<PathBuf>,
}

/// Called by the running service with its normal startup configuration
/// selection. Do not take a ConfigLocation or state Path from a tool request.
/// Does not initialize or migrate the runtime, open credentials, or create a DB.
pub fn open_live_profile(location: &ConfigLocation) -> Result<LiveReadProfile, &'static str> {
    let path = location.absolute_path();
    let config_dir = OwnedDirectory::open(path.parent().ok_or(NOT_READY)?.to_owned())?;
    let config_name = c_name(path.file_name().ok_or(NOT_READY)?).map_err(|_| NOT_READY)?;
    let Slot::Valid(config_file, raw) =
        read_slot(&config_dir.file, &config_name).map_err(|_| NOT_READY)?
    else {
        return Err(NOT_READY);
    };
    let config = location.normalize(&raw).map_err(|_| NOT_READY)?;
    let selected = location.state_dir(&config);
    let state_path = if selected.is_absolute() {
        lexical_absolute(&selected)
    } else {
        lexical_absolute(&location.cwd().join(selected))
    };
    let state = OwnedDirectory::open(state_path)?;
    if state.file.metadata().map_err(|_| NOT_READY)?.mode() & 0o077 != 0 {
        return Err(NOT_READY);
    }
    let mut private_paths = vec![path.to_owned(), location.home().join(".rel-ai-mcp")];
    for field in ["stateDir", "auditLogPath"] {
        if let Some(value) = config[field].as_str().filter(|value| !value.is_empty()) {
            let path = PathBuf::from(value);
            if path.is_absolute() {
                private_paths.push(lexical_absolute(&path));
            }
        }
    }
    let audit = config["auditLogPath"].as_str().filter(|value| !value.is_empty())
        .map(|value| lexical_absolute(&location.cwd().join(value)));
    let profile = LiveReadProfile {
        home: location.home().to_owned(),
        audit,
        config_dir,
        config_name,
        config_file,
        config,
        state,
        direct_permissions: false,
        private_paths,
    };
    profile.verify()?;
    Ok(profile)
}

impl LiveReadProfile {
    /// Current owner-read config for deriving the authenticated transport's
    /// alias permissions; it is never serialized as part of a Read result.
    pub fn config(&self) -> &Value {
        &self.config
    }

    /// A verified local-admin or trusted stdio transport may select the
    /// existing opt-in host filesystem capability. The default is denied
    /// and the server-owned config switch must also be enabled. Never call
    /// this based on an MCP field, the requested path, or an alias set.
    pub fn with_local_admin_read(mut self) -> Self {
        self.direct_permissions = true;
        self
    }

    pub(super) fn direct_private_paths(&self) -> Option<&[PathBuf]> {
        self.direct_permissions
            .then_some(self.private_paths.as_slice())
    }

    pub(super) fn snapshot_identity(&self, effect: &PreparedReadEffect) -> Result<String, &'static str> {
        let config = self.config_file.metadata();
        let state = self.state.file.metadata().map_err(|_| NOT_READY)?;
        let identity = (
            effect.workspace(), effect.work_id(), effect.clear_revision(),
            &effect.fingerprint, effect.connector, &self.home,
            config.dev(), config.ino(), config.ctime(), config.ctime_nsec(),
            state.dev(), state.ino(),
        );
        serde_json::to_string(&identity).map_err(|_| NOT_READY)
    }

    pub(super) fn snapshot_paths(&self) -> Result<(relai_read_action::SnapshotPaths, PathBuf, PathBuf), &'static str> {
        let paths = relai_read_action::SnapshotPaths::from_profile(
            &self.state.file,
            &self.private_paths,
            self.private_paths.first().ok_or(NOT_READY)?,
            self.audit.as_deref(),
        )?;
        Ok((paths, self.state.path.clone(), self.home.join(".agents/skills")))
    }

    /// Owner exclusions, independent of direct-filesystem permission.
    pub(super) fn search_private_paths(&self) -> &[PathBuf] {
        &self.private_paths
    }

    fn verify(&self) -> Result<(), &'static str> {
        verify_snapshot(
            &self.config_dir.verify()?,
            &self.config_name,
            &self.config_file,
        )
        .map_err(|_| NOT_READY)?;
        if self
            .state
            .verify()?
            .metadata()
            .map_err(|_| NOT_READY)?
            .mode()
            & 0o077
            != 0
        {
            return Err(NOT_READY);
        }
        Ok(())
    }

    pub(crate) fn prepare_reveal_target(
        &self, profile: &File, config: &Value, alias: &str, path: &str, identity: (u64, u64, bool),
    ) -> Result<(relai_read_action::ConfiguredReadRoot, relai_read_action::ConfiguredRevealPath), &'static str> {
        let workspace = crate::workspace::resolve(config, alias).map_err(|_| NOT_READY)?;
        if workspace.alias != alias { return Err(NOT_READY); }
        let configured = &config["workspaces"][alias];
        let root = relai_read_action::ConfiguredReadRoot::admit(configured, &workspace.root, profile)?;
        let target = root.prepare_reveal_path(configured, profile, &self.private_paths, path, identity)?;
        Ok((root, target))
    }

    pub(crate) fn with_browser_upload(
        &self,
        alias: &str,
        label: &str,
        assign: impl FnOnce(&std::fs::Metadata) -> Result<(), &'static str>,
    ) -> Result<u64, &'static str> {
        self.with_verified_state(|profile, _, config| {
            let workspace = crate::workspace::resolve(config, alias).map_err(|_| NOT_READY)?;
            if workspace.alias != alias {
                return Err(NOT_READY);
            }
            let configured = &config["workspaces"][alias];
            let root = relai_read_action::ConfiguredReadRoot::admit(configured, &workspace.root, profile)?;
            root.with_browser_upload(label, configured, profile, &self.private_paths, assign)
        })
    }

    /// Internal owner-only entry: named config and state custody must still
    /// be current before and after the native action, not supplied by a frame.
    pub(crate) fn with_verified_state<T>(
        &self,
        run: impl FnOnce(&File, &std::path::Path, &Value) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        self.verify()?;
        let result = run(&self.state.file, &self.state.path, &self.config)?;
        self.verify()?;
        Ok(result)
    }

    pub(super) fn with_actor<T>(
        &self,
        with_work: bool,
        principal_fingerprint: &str,
        aliases: &BTreeSet<String>,
        connector: bool,
        run: impl FnOnce(&mut LiveRead<'_>, &Value) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        if !fingerprint_valid(principal_fingerprint) {
            return Err("AUTHORIZATION_DENIED");
        }
        self.with_verified_state(|profile, state, config| {
            let mut history = if with_work {
                if !profile_is_exclusive_to_service(config, profile) {
                    return Err(HISTORY);
                }
                Some(LiveReadHistory::open(profile, state)?)
            } else {
                None
            };
            let response = run(
                &mut LiveRead {
                    profile,
                    direct_private_paths: self.direct_private_paths(),
                    work_db: history.as_mut().map(LiveReadHistory::connection),
                    principal_fingerprint,
                    repository_read_aliases: aliases,
                    connector,
                },
                config,
            )?;
            if let Some(open) = history {
                open.verify(profile)?;
                if !profile_is_exclusive_to_service(config, profile) {
                    return Err(HISTORY);
                }
            }
            Ok(response)
        })
    }

    /// Direct use of the canonical action has the same owner, validation, and
    /// result as the queued caller. No independent read opens Work storage.
    pub fn call_read(
        &self,
        args: &Map<String, Value>,
        fingerprint: &str,
        aliases: &BTreeSet<String>,
        connector: bool,
    ) -> Result<Value, &'static str> {
        self.with_actor(
            requested_work(args)?.is_some(),
            fingerprint,
            aliases,
            connector,
            |actor, config| {
                let effect = actor.prepare(args, config)?;
                effect.execute(actor, config, &mut || Ok(()), Some(&self.private_paths))
            },
        )
    }

    pub(super) fn prepare_effect(
        &self,
        args: &Map<String, Value>,
        fingerprint: &str,
        aliases: &BTreeSet<String>,
        connector: bool,
        policy: Option<super::PreparePolicy>,
    ) -> Result<PreparedReadEffect, &'static str> {
        self.with_actor(
            requested_work(args)?.is_some(),
            fingerprint,
            aliases,
            connector,
            |actor, config| actor.prepare_for(args, config, policy),
        )
    }

    /// Execute the same already-admitted effect only after the actual queue
    /// releases it. Work and profile custody are rechecked before data I/O
    /// and before disclosure; a stale scope never falls back.
    pub fn execute_prepared_read(
        &self,
        effect: PreparedReadEffect,
        aliases: &BTreeSet<String>,
        on_effect: &mut dyn FnMut() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        let fingerprint = effect.fingerprint.clone();
        self.with_actor(
            effect.work_id().is_some(),
            &fingerprint,
            aliases,
            effect.connector,
            |actor, config| effect.execute(actor, config, on_effect, Some(&self.private_paths)),
        )
    }

    /// Installed Go requires the matching parent-held claim in addition to
    /// ordinary Work admission. The claim is checked on the same held live
    /// connection immediately before execution and after it, before a result
    /// can leave the profile fence. Independent Read never opens Work here.
    pub fn execute_installed_prepared_read(
        &self,
        effect: PreparedReadEffect,
        aliases: &BTreeSet<String>,
        handoff_token: &str,
        on_effect: &mut dyn FnMut() -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        let fingerprint = effect.fingerprint.clone();
        let work_id = effect.work_id().map(str::to_owned);
        self.with_actor(
            work_id.is_some(),
            &fingerprint,
            aliases,
            effect.connector,
            |actor, config| {
                if let Some(id) = work_id.as_deref() {
                    verify_work_read_handoff(
                        actor.work_db.as_deref().ok_or(HANDOFF)?,
                        id,
                        handoff_token,
                    )?;
                }
                let result = effect.execute(actor, config, on_effect, Some(&self.private_paths));
                if let Some(id) = work_id.as_deref() {
                    verify_work_read_handoff(
                        actor.work_db.as_deref().ok_or(HANDOFF)?,
                        id,
                        handoff_token,
                    )?;
                }
                result
            },
        )
    }

    pub fn read_resource(
        &self,
        uri: &str,
        principal_fingerprint: &str,
        repository_read_aliases: &BTreeSet<String>,
    ) -> Result<Value, &'static str> {
        self.with_verified_state(|profile, _, config| {
            // Check the current named profile after success or denial.
            // A stale explanation must not survive a changed policy snapshot.
            Ok(LiveRead {
                profile,
                direct_private_paths: None,
                work_db: None,
                principal_fingerprint,
                repository_read_aliases,
                connector: false,
            }
            .read_resource(uri, config, Some(&self.private_paths)))
        })?
    }

    /// Installed receiver reports only stable privacy-preserving resource codes.
    pub fn read_installed_resource(
        &self,
        uri: &str,
        principal_fingerprint: &str,
        repository_read_aliases: &BTreeSet<String>,
    ) -> Result<Value, &'static str> {
        self.read_resource(uri, principal_fingerprint, repository_read_aliases)
            .map_err(super::artifact::installed_reply_code)
    }
}
