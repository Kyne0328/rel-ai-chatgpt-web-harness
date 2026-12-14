//! Work.context runs inside the Work queue's existing authenticated turn.
//! Any first workspace binding is already settled by that sole writer.
//! Use the configured Snapshot reader in-process without acquiring a second
//! Work lease or emitting a second public tools/call receipt.
use super::{LiveReadProfile, PreparePolicy, ReadPreparation, ReadTarget, snapshot};
use crate::installed_action_protocol::{
    ActionResult, EffectChannel, InstalledAction, InstalledPreparedAction, InstalledPreparedScope,
    WorkPhase,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

mod ranking;

const FAILED: &str = "NATIVE_WORK_CONTEXT_UNAVAILABLE";
const DENIED: &str = "AUTHORIZATION_DENIED";

#[derive(Deserialize, Copy, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Compact,
    Full,
    None,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Turn {
    action: String,
    workspace: String,
    work_id: String,
    bootstrap: Mode,
    #[serde(rename = "instructionPath")]
    instruction_path: Option<String>,
    owner: String,
    epoch: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Facts {
    owner: String,
    workspace: String,
    work_id: String,
    epoch: String,
    intent: String,
    title: bool,
    objective: bool,
    active_related_work: bool,
    supplemental: Option<ranking::Supplemental>,
}

impl Turn {
    fn parse(
        args: Map<String, Value>,
        fingerprint: &str,
        aliases: &BTreeSet<String>,
    ) -> Result<Self, &'static str> {
        let turn: Self =
            serde_json::from_value(Value::Object(args)).map_err(|_| "INVALID_TOOL_ARGUMENTS")?;
        if turn.action != "context"
            || turn.owner != fingerprint
            || turn.work_id.is_empty()
            || turn.work_id.encode_utf16().count() > 200
            || turn.work_id.chars().any(char::is_control)
            || turn.epoch.parse::<u64>().is_err()
            || (!turn.workspace.is_empty() && !aliases.contains(&turn.workspace))
            || turn
                .instruction_path
                .as_ref()
                .is_some_and(|p| p.chars().count() > 1000)
        {
            return Err(DENIED);
        }
        Ok(turn)
    }

    fn snapshot_args(&self) -> Map<String, Value> {
        let mut args = Map::new();
        args.insert("workspace".into(), json!(self.workspace));
        args.insert("includeFiles".into(), json!(self.bootstrap == Mode::Full));
        if self.bootstrap == Mode::Compact {
            args.insert("maxEntries".into(), json!(64));
        }
        if let Some(path) = &self.instruction_path {
            args.insert("instructionPath".into(), json!(path));
        }
        args
    }

    fn respond(&self, channel: &mut dyn EffectChannel, snapshot: Value) -> ActionResult {
        let request = json!({"workId": self.work_id, "workspace": self.workspace, "bootstrap": self.bootstrap});
        let facts: Facts =
            serde_json::from_value(channel.work_context(request)?).map_err(|_| FAILED)?;
        let bound = !self.workspace.is_empty();
        if facts.owner != self.owner
            || facts.workspace != self.workspace
            || facts.work_id != self.work_id
            || facts.epoch != self.epoch
            || facts.supplemental.is_some() != (bound && self.bootstrap != Mode::None)
        {
            return Err("TASK_HISTORY_UNAVAILABLE");
        }
        // The live Work producer retains its display strings and projected
        // records (including lone UTF-16 units). Only these fixed slots and
        // the chosen group ordinals are materialized after the final fence.
        let mut result = json!({
            "ok":true, "work_id": self.work_id, "status":"planning", "identity":"work_session",
            "intent":facts.intent,
            "nextAction":if bound {
                format!("Use work_id \"{}\" for this goal and keep its durable plan updated for multi-step tracking as the work advances.", self.work_id)
            } else {
                format!("Use work_id \"{}\" for this goal. No project is bound yet; keep the durable plan updated and name an authorized workspace on the first project operation if one becomes necessary.", self.work_id)
            }
        });
        if facts.title {
            result["title"] = Value::Null;
        }
        if facts.objective {
            result["objective"] = Value::Null;
        }
        if facts.active_related_work {
            result["activeRelatedWork"] = Value::Null;
        }
        if bound {
            result["workspace"] = json!(self.workspace);
            result["workspaceBinding"] = json!({"alias": self.workspace});
            if let Some(extra) = facts.supplemental {
                if snapshot["ok"] != true || snapshot["workspace"] != self.workspace {
                    return Err("SNAPSHOT_UNAVAILABLE");
                }
                let mut bootstrap = project(&snapshot, self.bootstrap);
                let groups = extra.select(&snapshot["skills"])?;
                bootstrap.as_object_mut().ok_or(FAILED)?.extend(groups);
                bootstrap["recoveredTask"] = Value::Null;
                if extra.summary {
                    bootstrap["hostContextSummary"] = Value::Null;
                }
                if extra.cached {
                    bootstrap["repositoryIntelligence"] = Value::Null;
                }
                result["bootstrap"] = bootstrap;
            } else if let Some(guidance) = instructions(&snapshot) {
                result["bootstrap"] = json!({"projectInstructions":guidance});
            }
        }
        Ok(result)
    }
}

impl LiveReadProfile {
    pub fn prepare_installed_context(
        self,
        args: Map<String, Value>,
        fingerprint: &str,
        aliases: BTreeSet<String>,
        connector: bool,
    ) -> Result<InstalledAction, &'static str> {
        let turn = Turn::parse(args, fingerprint, &aliases)?;
        let scope = InstalledPreparedScope {
            workspace_alias: turn.workspace.clone(),
            work_id: Some(turn.work_id.clone()),
            work_phase: WorkPhase::Host,
            clear_revision: None,
        };
        if turn.workspace.is_empty() {
            return Ok(InstalledAction::Ready(InstalledPreparedAction {
                scope,
                execute: Box::new(move |_, channel| {
                    self.with_verified_state(|_, _, _| {
                        channel.started()?;
                        turn.respond(channel, Value::Null)
                    })
                }),
            }));
        }
        // Only the owner constructs this request. Neither a Work ID nor a
        // write/settlement argument can enter the internal repository scan.
        let args = turn.snapshot_args();
        let ReadPreparation::Ready(effect) = self.prepare_with_policy(
            &args,
            fingerprint,
            &aliases,
            connector,
            PreparePolicy {
                configured: snapshot::validate,
                direct: None,
            },
        )?
        else {
            return Err(DENIED);
        };
        if effect.workspace() != turn.workspace || effect.work_id().is_some() {
            return Err(DENIED);
        }
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope,
            execute: Box::new(move |id, channel| {
                let (answer, parked) = self.with_actor(
                    false,
                    &effect.fingerprint,
                    &aliases,
                    connector,
                    |actor, config| {
                        effect.verify(actor, config, true)?;
                        channel.started()?;
                        let (body, parked) = if turn.bootstrap == Mode::None {
                            // Guidance only. Do not inventory the tree, Git, skills,
                            // manifests, journal, history or repository cache.
                            let ReadTarget::Configured { workspace, .. } = &effect.target else {
                                return Err(DENIED);
                            };
                            let (paths, _, _) = self.snapshot_paths()?;
                            (
                                relai_snapshot::normal::read_instructions(
                                    &paths,
                                    &workspace.root,
                                    turn.instruction_path.as_deref(),
                                ),
                                None,
                            )
                        } else {
                            self.observe_snapshot(
                                &effect,
                                &args,
                                config,
                                false,
                                id,
                                channel.snapshot_progress(),
                                true,
                            )?
                        };
                        let answer = turn.respond(channel, body)?;
                        effect.verify(actor, config, true)?;
                        Ok((answer, parked))
                    },
                )?;
                if let Some(progress) = parked {
                    channel.park_snapshot(progress)?;
                }
                Ok(answer)
            }),
        }))
    }
}

fn strings(v: &Value) -> Vec<&str> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(relai_config_domain::config::trim)
        .filter(|s| !s.is_empty())
        .collect()
}

fn instructions(value: &Value) -> Option<Value> {
    let sources = strings(&value["sources"]);
    let content = value["content"].as_str().unwrap_or_default();
    let rejected = value["rejectedSources"]
        .as_array()
        .filter(|v| !v.is_empty());
    let error = relai_config_domain::config::trim(value["error"].as_str().unwrap_or_default());
    if sources.is_empty() && content.is_empty() && rejected.is_none() && error.is_empty() {
        return None;
    }
    let mut out = json!({"sources":sources, "content":content});
    for key in ["engineeringWorkflow", "precedence", "targetPath"] {
        if let Some(text) = value[key].as_str().filter(|s| !s.is_empty())
            && (key != "precedence" || sources.len() > 1)
            && (key != "targetPath" || text != ".")
        {
            out[key] = json!(text);
        }
    }
    if value["truncated"] == true {
        out["truncated"] = json!(true);
    }
    if let Some(rejected) = rejected {
        out["rejectedSources"] = json!(rejected);
    }
    if !error.is_empty() {
        out["error"] = json!(error);
    }
    Some(out)
}

// Never copy the raw Snapshot body. The connector also receives Work's
// projection, not the independent Snapshot connector's reduced body.
fn project(snapshot: &Value, mode: Mode) -> Value {
    let mut out = json!({"mode":mode});
    if mode == Mode::Full {
        for key in [
            "manifests",
            "discoveredCommands",
            "projectInstructions",
            "skills",
            "skillDiscovery",
            "truncated",
            "hints",
            "git",
            "recommendedFlow",
            "fileCount",
            "files",
            "manifestContents",
            "skipped",
            "writeGuidance",
            "operationJournal",
        ] {
            if let Some(value) = snapshot.get(key) {
                out[key] = value.clone();
            }
        }
        return out;
    }
    for key in ["manifests", "hints"] {
        let values = strings(&snapshot[key]);
        if !values.is_empty() {
            out[key] = json!(values);
        }
    }
    if snapshot["truncated"] == true {
        out["truncated"] = json!(true);
    } else if snapshot["fileCount"].is_number() {
        out["fileCount"] = snapshot["fileCount"].clone();
    }
    if snapshot["skillDiscovery"]["truncated"] == true {
        out["skillDiscovery"] = snapshot["skillDiscovery"].clone();
    }
    if let Some(v) = instructions(&snapshot["projectInstructions"]) {
        out["projectInstructions"] = v;
    }
    let git = &snapshot["git"];
    if git.is_object() {
        let mut compact = json!({});
        let branch = relai_config_domain::config::trim(git["branch"].as_str().unwrap_or_default());
        if !branch.is_empty() {
            compact["branch"] = json!(branch);
        }
        if git["aheadBehind"].is_object() {
            compact["aheadBehind"] = git["aheadBehind"].clone();
        }
        if git["unborn"] == true {
            compact["unborn"] = json!(true);
        }
        if git["dirtyFiles"].is_number() {
            compact["dirtyFiles"] = git["dirtyFiles"].clone();
        }
        let mut files = strings(&git["changedFiles"]);
        files.truncate(20);
        if !files.is_empty() {
            compact["changedFiles"] = json!(files);
        }
        out["git"] = compact;
    }
    out
}
