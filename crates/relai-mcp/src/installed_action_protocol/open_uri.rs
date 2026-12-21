//! The authenticated Debian desktop queue admits one system association.
//! Public data provides only a normalized URI or a plain application ID.
#[path = "open_uri_launcher.rs"]
pub(super) mod launcher;
use launcher::{ApplicationLaunch, Launch, UNAVAILABLE};

use super::{InstalledAction, InstalledPreparedAction, InstalledPreparedScope, WorkPhase};
use crate::live_read::LiveReadProfile;
use relai_read_action::profile_is_exclusive_to_service;
use relai_work::read_authority::{
    ActiveWorkPolicy, LiveReadHistory, admit_active_work, fingerprint_valid,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    os::unix::fs::MetadataExt,
    path::Path,
};

const NODE: &str = "/usr/libexec/rel-ai-mcp-launcher/resources/node-runtime/node";
const DESKTOP: &str = "/usr/bin/rel-ai-mcp";

pub(super) fn association_display() -> bool {
    std::env::var_os("DISPLAY").is_some_and(|s| !s.is_empty())
        || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|s| !s.is_empty())
}

pub(super) fn owned_debian_desktop() -> bool {
    fn installed_process(pid: u32, expected: &str) -> bool {
        let path = format!("/proc/{pid}/exe");
        let Some((exe, installed)) = fs::metadata(&path)
            .ok()
            .zip(fs::symlink_metadata(expected).ok())
        else {
            return false;
        };
        fs::read_link(path).is_ok_and(|p| p == Path::new(expected))
            && installed.is_file()
            && installed.uid() == 0
            && installed.mode() & 0o022 == 0
            && (exe.dev(), exe.ino()) == (installed.dev(), installed.ino())
    }
    let node = unsafe { libc::getppid() } as u32;
    if node <= 1 || !installed_process(node, NODE) {
        return false;
    }
    let Some(desktop) = fs::read_to_string(format!("/proc/{node}/status"))
        .ok()
        .and_then(|info| {
            info.lines()
                .find_map(|line| line.strip_prefix("PPid:"))?
                .trim()
                .parse::<u32>()
                .ok()
        })
    else {
        return false;
    };
    desktop > 1
        && installed_process(desktop, DESKTOP)
        && unsafe { libc::getppid() } as u32 == node
        && installed_process(node, NODE)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Intent {
    workspace: String,
    #[serde(rename = "work_id")]
    work_id: Option<String>,
    clear_revision: Option<u64>,
}

// Remove exactly one target before decoding the common owner scope. Extra
// keys, including a second target (even null), fail deny_unknown_fields.
enum Association {
    Uri(Launch),
    Application(ApplicationLaunch),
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
            || !association_display()
            || config["computerControl"]["enabled"].as_bool() != Some(true)
            || crate::workspace::resolve(config, &self.workspace)
                .map_err(|_| UNAVAILABLE)?
                .alias
                != self.workspace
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
    pub fn prepare_installed_association(
        self,
        mut args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        let (action, key) = match args.remove("action").as_ref().and_then(Value::as_str) {
            Some("open_uri") => ("open_uri", "uri"),
            Some("launch_application") => ("launch_application", "application"),
            _ => return Err("AUTHORIZATION_DENIED"),
        };
        let Some(Value::String(target)) = args.remove(key) else {
            return Err("AUTHORIZATION_DENIED");
        };
        let intent: Intent =
            serde_json::from_value(Value::Object(args)).map_err(|_| UNAVAILABLE)?;
        if !fingerprint_valid(principal)
            || !aliases.contains(&intent.workspace)
            || intent.work_id.is_some() != intent.clear_revision.is_some()
        {
            return Err("AUTHORIZATION_DENIED");
        }
        self.with_verified_state(|file, state, config| {
            intent.verify_scope(principal, file, state, config)
        })?;
        let launch = if action == "launch_application" {
            Association::Application(ApplicationLaunch::prepare(&target)?)
        } else {
            Association::Uri(Launch::prepare(&target)?)
        };
        let principal = principal.to_owned();
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope: InstalledPreparedScope {
                workspace_alias: intent.workspace.clone(),
                work_id: intent.work_id.clone(),
                work_phase: WorkPhase::Host,
                clear_revision: intent.clear_revision,
            },
            execute: Box::new(move |_, channel| {
                let before = || {
                    self.with_verified_state(|file, state, config| {
                        intent.verify_scope(&principal, file, state, config)
                    })?;
                    channel.started()
                };
                match launch {
                    Association::Uri(uri) => uri.spawn_once(before)?,
                    Association::Application(app) => app.launch_once(before)?,
                }
                Ok(
                    json!({"ok":true,"workspace":intent.workspace,"action":action,(key):target,"platform":"linux"}),
                )
            }),
        }))
    }
}
