//! Installed relai_validate:diagnostics. The host already owns the generic
//! authenticated Work turn and each command's durable mutation registration.
//! Only this action selects units, normalizes stderr/stdout, decides which
//! rows survive and determines the public result. Nothing supplied by a guest
//! command is interpreted as an owner frame.
use super::{
    ActionResult, InstalledAction, InstalledPreparedAction, InstalledPreparedScope, VERSION,
    WorkPhase,
};
use crate::{frames::write_stdio_reply, live_read::LiveReadProfile, workspace};
use relai_config_domain::config::trim;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeSet,
    fs::File,
    io::{BufRead, Read, Write},
    os::unix::fs::MetadataExt,
};

mod projection;
const DENIED: &str = "NATIVE_DIAGNOSTICS_UNAVAILABLE";
const INVALID: &str = "INVALID_TOOL_ARGUMENTS";
// Each process retains two bounded 8 MiB streams. JSON's worst case for a
// single UTF-8 byte is a six-byte escape; never accumulate the whole plan.
const MAX_UNIT: u64 = 2 * 8 * 1024 * 1024 * 6 + 16 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scope {
    workspace: String,
    #[serde(rename = "work_id")]
    work: Option<String>,
    clear_revision: Option<u64>,
    root_identity: [String; 2],
    max_results: f64,
    stop_on_failure: bool,
    action: String,
}

impl LiveReadProfile {
    pub fn prepare_installed_diagnostics(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        let scope: Scope = serde_json::from_value(Value::Object(args)).map_err(|_| INVALID)?;
        if scope.action != "diagnostics"
            || !scope.max_results.is_finite()
            || !(1.0..=5000.0).contains(&scope.max_results)
            || scope.work.as_deref().is_some_and(|w| trim(w).is_empty())
            || scope.work.is_some() != scope.clear_revision.is_some()
        {
            return Err(INVALID);
        }
        if !relai_work::read_authority::fingerprint_valid(principal)
            || !aliases.contains(&scope.workspace)
        {
            return Err("AUTHORIZATION_DENIED");
        }
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope: InstalledPreparedScope {
                workspace_alias: scope.workspace.clone(),
                work_id: scope.work.clone(),
                work_phase: WorkPhase::Host,
                clear_revision: scope.clear_revision,
            },
            execute: Box::new(move |_, channel| {
                self.with_verified_state(|_, _, config| {
                    let selected =
                        workspace::resolve(config, &scope.workspace).map_err(|_| DENIED)?;
                    let root = File::open(&selected.root).map_err(|_| DENIED)?;
                    let identity = || {
                        let stat = selected.root.metadata().map_err(|_| DENIED)?;
                        let held = root.metadata().map_err(|_| DENIED)?;
                        if !held.is_dir()
                            || held.dev() != stat.dev()
                            || held.ino() != stat.ino()
                            || [held.dev().to_string(), held.ino().to_string()]
                                != scope.root_identity
                        {
                            return Err(DENIED);
                        }
                        Ok(())
                    };
                    if selected.alias != scope.workspace {
                        return Err(DENIED);
                    }
                    identity()?;
                    channel.started()?;
                    let result = channel.diagnostics(
                        &selected.alias,
                        selected.root.to_str().ok_or(DENIED)?,
                        scope.max_results.floor() as usize,
                        scope.stop_on_failure,
                    )?;
                    identity()?;
                    Ok(result)
                })
            }),
        }))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Host<T> {
    version: u8,
    request_id: String,
    diagnostics: T,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inputs {
    explicit: bool,
    candidates: Vec<String>,
}

impl Inputs {
    fn select(&self) -> Result<Vec<usize>, &'static str> {
        if self.explicit && self.candidates.len() > 51 {
            return Err(INVALID);
        }
        let mut indexes = Vec::new();
        let mut seen = BTreeSet::new();
        for (index, command) in self.candidates.iter().enumerate() {
            if command.contains('\0')
                || trim(command).is_empty()
                || command.encode_utf16().count() > 20_000
            {
                return Err(INVALID);
            }
            if self.explicit {
                if seen.insert(command) {
                    indexes.push(index);
                }
            } else {
                let name = command.to_lowercase();
                if [
                    "typecheck",
                    "tsc",
                    "eslint",
                    "lint",
                    "analyse",
                    "analyze",
                    "mypy",
                    "pyright",
                    "ruff",
                    "vet",
                    "clippy",
                    "doctor",
                    "check",
                ]
                .iter()
                .any(|token| name.contains(token))
                {
                    indexes.push(index);
                }
            }
        }
        if !self.explicit && indexes.is_empty() {
            indexes.extend(0..self.candidates.len().min(2));
        }
        Ok(indexes)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Summary {
    count: usize,
    timed_out: bool,
    cancelled: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Unit {
    index: usize,
    ok: bool,
    timed_out: bool,
    cancelled: bool,
    stdout: String,
    stderr: String,
}

fn receive<T: DeserializeOwned>(
    input: &mut impl BufRead,
    id: &str,
    limit: u64,
) -> Result<T, &'static str> {
    let mut bytes = Vec::new();
    let n = input
        .take(limit + 1)
        .read_until(b'\n', &mut bytes)
        .map_err(|_| DENIED)?;
    if n as u64 > limit || !bytes.ends_with(b"\n") {
        return Err(DENIED);
    }
    let frame: Host<T> = serde_json::from_slice(&bytes).map_err(|_| DENIED)?;
    if frame.version != VERSION || frame.request_id != id {
        return Err(DENIED);
    }
    Ok(frame.diagnostics)
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    root: &str,
    limit: usize,
    stop_on_failure: bool,
) -> ActionResult {
    // Keep ordinary control frames small. The candidate list alone can be
    // 51 x 20,000 UTF-16 units, before JSON escaping. It is sent only on Go.
    let available: Inputs = receive(input, id, 8 * 1024 * 1024)?;
    let positions = available.select()?;
    let total = positions.len();
    if total == 0 {
        return Ok(
            json!({"ok":false,"workspace":alias,"commands":[],"diagnostics":[],
            "message":"No diagnostic command was detected. Pass command or configure lint/typecheck/analyze/vet/clippy checks."}),
        );
    }
    // Only ordinals return to the already authorized host. The guest cannot
    // change a cwd, add shell text, or turn this into a second public Exec.
    let plan = json!({"version":VERSION, "requestId":id, "diagnosticPlan":{
        "positions":positions, "stopOnFailure":stop_on_failure
    }});
    if !write_stdio_reply(output, &plan, true).map_err(|_| DENIED)? {
        return Err(DENIED);
    }
    let summary: Summary = receive(input, id, 2048)?;
    if summary.count > total {
        return Err(DENIED);
    }
    let mut ok = summary.count == total;
    let mut timed_out = summary.timed_out;
    let mut cancelled = summary.cancelled;
    let mut previous = None;
    let mut completed = 0usize;
    let mut projection = projection::Projection::new(limit)?;
    for ordinal in 0..summary.count {
        let unit: Unit = receive(input, id, MAX_UNIT)?;
        if previous.is_some_and(|index| index >= unit.index) {
            return Err(DENIED);
        }
        let command = &available.candidates[*positions.get(unit.index).ok_or(DENIED)?];
        previous = Some(unit.index);
        ok &= unit.ok;
        timed_out |= unit.timed_out;
        cancelled |= unit.cancelled;
        completed += usize::from(!unit.cancelled);
        let (count, rows) = projection.unit(root, command, &unit.stdout, &unit.stderr)?;
        let observed = json!({"version":VERSION, "requestId":id, "diagnosticRows":{
            "ordinal":ordinal, "index":unit.index, "count":count, "rows":rows
        }});
        if !write_stdio_reply(output, &observed, true).map_err(|_| DENIED)? {
            return Err(DENIED);
        }
    }
    let (count, truncated) = projection.finish()?;
    Ok(
        json!({"ok":ok && !timed_out && !cancelled,"workspace":alias,"diagnosticCount":count,
        "completedUnits":completed,"totalUnits":total,"cancelled":cancelled,"timedOut":timed_out,
        "truncated":truncated}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_preserves_explicit_order_and_adopts_only_catalog_ordinals() {
        let select = |explicit, items: &[&str]| {
            Inputs {
                explicit,
                candidates: items.iter().map(|s| (*s).to_owned()).collect(),
            }
            .select()
            .unwrap()
        };
        assert_eq!(select(true, &["node", "node", "lint"]), vec![0, 2]);
        assert_eq!(
            select(false, &["test", "cargo clippy", "npm run lint"]),
            vec![1, 2]
        );
        assert_eq!(select(false, &["test", "build", "extra"]), vec![0, 1]);
    }

    #[test]
    fn stale_or_foreign_observations_cannot_complete_the_action() {
        let frame = |request, body: Value| {
            format!(
                "{}\n",
                json!({"version":VERSION,
            "requestId":request, "diagnostics":body})
            )
        };
        let inputs = frame("a", json!({"candidates":["lint"],"explicit":true}));
        let stats = frame("a", json!({"count":1,"timedOut":false,"cancelled":false}));
        let outcome =
            json!({"index":0,"ok":true,"timedOut":false,"cancelled":false,"stdout":"","stderr":""});
        for id in ["a", "b"] {
            let input = format!("{inputs}{stats}{}", frame(id, outcome.clone()));
            let result = run(
                &mut input.as_bytes(),
                &mut Vec::new(),
                "a",
                "project",
                "/root",
                500,
                true,
            );
            assert_eq!(result.is_ok(), id == "a");
        }
    }
}
