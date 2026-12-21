//! Debian desktop only. The active owner's canonical action runs one local
//! file-manager selection, under the already-queued public Desktop request.
#[path = "reveal_file_manager.rs"]
mod file_manager;

use super::open_uri::owned_debian_desktop;
use super::{InstalledAction, InstalledPreparedAction, InstalledPreparedScope, WorkPhase};
use crate::live_read::LiveReadProfile;
use relai_read_action::profile_is_exclusive_to_service;
use relai_work::read_authority::{
    ActiveWorkPolicy, LiveReadHistory, admit_active_work, fingerprint_valid,
};
use ring::rand::{SecureRandom, SystemRandom};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{collections::BTreeSet, fs::File, path::Path};

const UNAVAILABLE: &str = "NATIVE_DESKTOP_REVEAL_UNAVAILABLE";

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    File,
    Directory,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Intent {
    action: String,
    workspace: String,
    #[serde(rename = "work_id")]
    work_id: Option<String>,
    clear_revision: Option<u64>,
    path: String,
    kind: Kind,
    device: String,
    inode: String,
}

impl Intent {
    fn verify_scope(
        &self,
        principal: &str,
        file: &File,
        state: &Path,
        config: &Value,
    ) -> Result<(), &'static str> {
        if !owned_debian_desktop()
            || !std::env::var("DBUS_SESSION_BUS_ADDRESS")
                .is_ok_and(|a| file_manager::valid_session_address(&a))
            || config["computerControl"]["enabled"].as_bool() != Some(true)
        {
            return Err(UNAVAILABLE);
        }
        if let Some(id) = self.work_id.as_deref() {
            if !profile_is_exclusive_to_service(config, file) {
                return Err(UNAVAILABLE);
            }
            let mut history = LiveReadHistory::open(file, state)?;
            let work = admit_active_work(
                history.connection(),
                id,
                principal,
                ActiveWorkPolicy::Bound {
                    selected_workspace: Some(&self.workspace),
                },
            )
            .map_err(|error| error.code())?;
            if Some(work.clear_revision()) != self.clear_revision {
                return Err(UNAVAILABLE);
            }
            history.verify(file)?;
        }
        Ok(())
    }
}

impl LiveReadProfile {
    pub fn prepare_installed_reveal(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        let intent: Intent =
            serde_json::from_value(Value::Object(args)).map_err(|_| UNAVAILABLE)?;
        let number = |value: &str| {
            value
                .parse::<u64>()
                .ok()
                .filter(|n| n.to_string() == value)
                .ok_or(UNAVAILABLE)
        };
        if intent.action != "reveal_path"
            || !fingerprint_valid(principal)
            || !aliases.contains(&intent.workspace)
            || intent.work_id.is_some() != intent.clear_revision.is_some()
            || intent.path.is_empty()
            || intent.path.len() > 4096
        {
            return Err("AUTHORIZATION_DENIED");
        }
        let is_directory = matches!(intent.kind, Kind::Directory);
        let identity = (
            number(&intent.device)?,
            number(&intent.inode)?,
            is_directory,
        );
        let selected = self
            .with_verified_state(|file, state, config| {
                intent.verify_scope(principal, file, state, config)?;
                self.prepare_reveal_target(file, config, &intent.workspace, &intent.path, identity)
            })
            .map_err(|_| UNAVAILABLE)?;
        let principal = principal.to_owned();
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope: InstalledPreparedScope {
                workspace_alias: intent.workspace.clone(),
                work_id: intent.work_id.clone(),
                work_phase: WorkPhase::Host,
                clear_revision: intent.clear_revision,
            },
            execute: Box::new(move |_, channel| {
                // The stored selector and inode are carried from preflight.
                // Recheck everything before Started; after that never retry.
                let (root, target) = selected;
                let path = self
                    .with_verified_state(|file, state, config| {
                        intent.verify_scope(&principal, file, state, config)?;
                        root.verify(file)?;
                        target.verify()
                    })
                    .map_err(|_| UNAVAILABLE)?;
                let mut nonce = [0_u8; 16];
                SystemRandom::new()
                    .fill(&mut nonce)
                    .map_err(|_| UNAVAILABLE)?;
                file_manager::reveal(
                    path,
                    target.portal_target()?,
                    u128::from_ne_bytes(nonce),
                    || {
                        // The session-bus connection may itself block. Recheck
                        // the actual selected name/inode and scoped Work at the
                        // last point before dispatch, not merely before opening it.
                        self.with_verified_state(|file, state, config| {
                            intent.verify_scope(&principal, file, state, config)?;
                            root.verify(file)?;
                            if target.verify()? != path {
                                return Err(UNAVAILABLE);
                            }
                            Ok(())
                        })
                        .map_err(|_| UNAVAILABLE)?;
                        channel.started()
                    },
                )?;
                Ok(
                    json!({"ok":true,"workspace":intent.workspace,"action":"reveal_path",
                    "path":intent.path,"kind":if is_directory { "directory" } else { "file" },"platform":"linux"}),
                )
            }),
        }))
    }
}
