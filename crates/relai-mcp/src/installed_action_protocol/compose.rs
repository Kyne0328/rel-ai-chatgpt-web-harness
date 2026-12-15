//! Installed Compose owns the run, not the QuickJS interpreter. The host
//! retains opaque argument/result slots and the original public dispatcher.
//! A permit selects only the current worker slot; there is no command,
//! alternate principal, workspace, tool name or argv in a permit.
use super::{
    ActionResult, InstalledAction, InstalledPreparedAction, InstalledPreparedScope, VERSION,
    WorkPhase,
};
use crate::{frames::write_stdio_reply, live_read::LiveReadProfile};
use relai_config_domain::config::trim;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeSet,
    io::{BufRead, Read, Write},
};

const DENIED: &str = "NATIVE_COMPOSE_UNAVAILABLE";
const MIB: u64 = 1024 * 1024;
const CALLS: usize = 64;
const CONCURRENT: usize = 8;
const OUTPUTS: usize = 64;
const TEXT: u64 = 128 * 1024;
const IMAGES: usize = 4;

fn failure(code: &str, message: &str) -> Value {
    json!({"ok":false,"errorCode":code,"error":message,"retryable":false})
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scope {
    workspace: String,
    #[serde(rename = "work_id")]
    work: Option<String>,
    clear_revision: Option<u64>,
    source_bytes: u64,
    timeout_ms: u64,
    active_runs: u64,
    principal_runs: u64,
}

impl LiveReadProfile {
    pub fn prepare_installed_compose(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        let scope: Scope =
            serde_json::from_value(Value::Object(args)).map_err(|_| "INVALID_TOOL_ARGUMENTS")?;
        if scope.work.as_deref().is_some_and(|id| trim(id).is_empty())
            || scope.work.is_some() != scope.clear_revision.is_some()
            || !(100..=120_000).contains(&scope.timeout_ms)
        {
            return Err("INVALID_TOOL_ARGUMENTS");
        }
        if !relai_work::read_authority::fingerprint_valid(principal)
            || (!scope.workspace.is_empty() && !aliases.contains(&scope.workspace))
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
                // The outer call has already admitted the authenticated task.
                // Do not lock Work while its children take their own turns.
                self.with_verified_state(|_, _, config| {
                    if !scope.workspace.is_empty()
                        && !config["workspaces"].get(&scope.workspace).is_some_and(Value::is_object)
                    {
                        return Err(DENIED);
                    }
                    channel.started()?;
                    if !(1..=TEXT).contains(&scope.source_bytes) {
                        return Ok(failure("COMPOSITION_SOURCE_LIMIT",
                            "Provide nonempty JavaScript within the source byte limit."));
                    }
                    if scope.active_runs >= 4 || scope.principal_runs >= 2 {
                        return Ok(failure("COMPOSITION_BUSY",
                            "Composition capacity is occupied by active scripts or unsettled child calls."));
                    }
                    channel.compose(scope.timeout_ms, !scope.workspace.is_empty() || scope.work.is_some())
                })
            }),
        }))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Reply {
    version: u8,
    request_id: String,
    compose: Observation,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    ordinal: usize,
    event: Event,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Event {
    Call {
        request: Call,
    },
    Result {
        id: usize,
        result: Child,
    },
    Emit {
        output: String,
        bytes: u64,
        authorized: bool,
    },
    Done {
        code: String,
    },
    Settled {
        results: Vec<Option<Child>>,
    },
    Retained {
        complete: bool,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Call {
    id: usize,
    tool: String,
    bytes: u64,
    action: Option<String>,
    valid_object: bool,
    complete: bool,
    work_conflict: bool,
    workspace_conflict: bool,
    resolution_failed: bool,
}

impl Call {
    fn refusal(&self) -> Option<&'static str> {
        if !self.valid_object {
            Some("Nested arguments must be an object.")
        } else if self.tool == "relai_compose" {
            Some("Recursive composition is unavailable.")
        } else if self.resolution_failed {
            // The exact catalog/config error stays in the host's slot.
            Some("resolution")
        } else if let Some(action) = self.action.as_deref() {
            if (self.tool == "relai_work"
                && !matches!(action, "context" | "status" | "result" | "history" | "plan"))
                || (self.tool == "relai_validate" && self.complete)
            {
                Some(
                    "Task/Goal lifecycle controls and validate complete:true require direct calls outside composition.",
                )
            } else if self.work_conflict {
                Some("Nested calls must retain the composition work_id.")
            } else if self.workspace_conflict {
                Some("Nested calls must retain the composition workspace.")
            } else {
                None
            }
        } else {
            Some("Only public Rel.AI tools are available.")
        }
    }
}

#[derive(Deserialize, PartialEq, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Child {
    bytes: u64,
    dispatched: bool,
    tool_ok: bool,
    command_failed: bool,
    validation_failed: bool,
    serialization_failed: bool,
}

#[derive(Default)]
struct Run {
    calls: Vec<Value>,
    completed: Vec<Option<Child>>,
    pending: usize,
    outputs: usize,
    images: usize,
    output_bytes: u64,
    text_bytes: u64,
    result_bytes: u64,
}

impl Run {
    fn admit(&mut self, call: Call) -> ActionResult {
        if call.id != self.calls.len() + 1
            || !call.tool.starts_with("relai_")
            || call.tool.len() > 128
        {
            return Err(DENIED);
        }
        if self.calls.len() == CALLS || self.pending == CONCURRENT {
            return Ok(failure(
                "COMPOSITION_CALL_LIMIT",
                "Nested tool call or concurrency limit exceeded.",
            ));
        }
        if call.bytes > MIB {
            return Ok(failure(
                "COMPOSITION_ARGUMENT_LIMIT",
                "Nested arguments exceed the byte limit.",
            ));
        }
        let deny = call.refusal();
        let mut row = json!({"id":call.id,"tool":call.tool,"status":"pending"});
        if let Some(action) = call.action {
            row["action"] = json!(action);
        }
        if deny.is_none() {
            row["dispatched"] = json!(true);
        }
        self.calls.push(row);
        self.completed.push(None);
        self.pending += 1;
        Ok(json!({"op":"call","id":call.id,"deny":deny}))
    }

    fn emit(&mut self, output: &str, bytes: u64, authorized: bool) -> ActionResult {
        if self.outputs == OUTPUTS || bytes > 12 * MIB - self.output_bytes {
            return Ok(failure(
                "COMPOSITION_OUTPUT_LIMIT",
                "Composition output budget exceeded.",
            ));
        }
        match output {
            "text" if bytes > TEXT - self.text_bytes => {
                return Ok(failure(
                    "COMPOSITION_OUTPUT_LIMIT",
                    "Text output budget exceeded. Filter results before emitting.",
                ));
            }
            "text" => self.text_bytes += bytes,
            "image" if self.images == IMAGES || !authorized => {
                return Ok(failure(
                    "COMPOSITION_IMAGE_INVALID",
                    "image() requires an image returned by a child tool, within the image limit.",
                ));
            }
            "image" => self.images += 1,
            _ => return Err(DENIED),
        }
        self.outputs += 1;
        self.output_bytes += bytes;
        Ok(json!({"op":"emit","slot":self.outputs}))
    }

    fn record(&mut self, id: usize, child: Child) -> Result<(), &'static str> {
        let index = id.checked_sub(1).ok_or(DENIED)?;
        let row = self.calls.get_mut(index).ok_or(DENIED)?;
        if self.completed[index].is_some()
            || row.get("dispatched").is_some() != child.dispatched
            || (!child.dispatched && child.tool_ok)
        {
            return Err(DENIED);
        }
        let ok = child.tool_ok && !child.command_failed && !child.validation_failed;
        row["status"] = json!(if ok { "completed" } else { "failed" });
        row["toolOk"] = json!(child.tool_ok);
        row["ok"] = json!(ok);
        self.completed[index] = Some(child);
        self.pending -= 1;
        Ok(())
    }

    fn result(&mut self, id: usize, child: Child) -> ActionResult {
        let bytes = child.bytes;
        let invalid = child.serialization_failed;
        self.record(id, child)?;
        if invalid {
            return Ok(failure(
                "COMPOSITION_BRIDGE_ERROR",
                "A child result could not be serialized. Inspect its existing receipt.",
            ));
        }
        if bytes > 8 * MIB || bytes > 32 * MIB - self.result_bytes {
            return Ok(failure(
                "COMPOSITION_RESULT_LIMIT",
                "Nested result budget exceeded. Use narrower reads and inspect existing receipts before retrying.",
            ));
        }
        self.result_bytes += bytes;
        Ok(json!({"op":"deliver","id":id}))
    }

    fn settle(&mut self, results: Vec<Option<Child>>) -> Result<(), &'static str> {
        if results.len() != self.calls.len() {
            return Err(DENIED);
        }
        for (i, result) in results.into_iter().enumerate() {
            if self.completed[i].is_some() {
                if self.completed[i] != result {
                    return Err(DENIED);
                }
            } else if let Some(child) = result {
                self.record(i + 1, child)?;
            }
        }
        Ok(())
    }
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    timeout: u64,
    has_owner: bool,
) -> ActionResult {
    let mut ordinal = 0;
    let mut exchange = |command: Value| -> Result<Event, &'static str> {
        // At most one call, result and selected output event per budgeted
        // slot, plus start, the terminating event, settle and retention.
        if ordinal > CALLS * 2 + OUTPUTS + 4 {
            return Err(DENIED);
        }
        let frame = json!({"version":VERSION,"requestId":id,"composeRequest":{"ordinal":ordinal,"command":command}});
        if !write_stdio_reply(output, &frame, true).map_err(|_| DENIED)? {
            return Err(DENIED);
        }
        let mut bytes = Vec::new();
        let n = input
            .by_ref()
            .take(MIB + 1)
            .read_until(b'\n', &mut bytes)
            .map_err(|_| DENIED)?;
        if n as u64 > MIB || !bytes.ends_with(b"\n") {
            return Err(DENIED);
        }
        let reply: Reply = serde_json::from_slice(&bytes).map_err(|_| DENIED)?;
        if reply.version != VERSION || reply.request_id != id || reply.compose.ordinal != ordinal {
            return Err(DENIED);
        }
        ordinal += 1;
        Ok(reply.compose.event)
    };
    let mut state = Run::default();
    let mut command = json!({"op":"start","timeoutMs":timeout});
    let mut outcome = loop {
        command = match exchange(command)? {
            Event::Call { request } => state.admit(request)?,
            Event::Result { id, result } => state.result(id, result)?,
            Event::Emit {
                output,
                bytes,
                authorized,
            } => state.emit(&output, bytes, authorized)?,
            Event::Done { code } => {
                break match code.as_str() {
                    "" => json!({"ok":true}),
                    "COMPOSITION_TIME_LIMIT"
                    | "COMPOSITION_CANCELLED"
                    | "COMPOSITION_RUNTIME_ERROR"
                    | "COMPOSITION_SCRIPT_ERROR"
                    | "COMPOSITION_CPU_LIMIT"
                    | "COMPOSITION_UNAWAITED_CALLS"
                    | "COMPOSITION_UNRESOLVED_PROMISE"
                    | "COMPOSITION_BRIDGE_ERROR" => failure(&code, ""),
                    _ => return Err(DENIED),
                };
            }
            _ => return Err(DENIED),
        };
        if command["ok"] == false {
            break command;
        }
    };
    let Event::Settled { results } = exchange(json!({"op":"stop"}))? else {
        return Err(DENIED);
    };
    state.settle(results)?;
    let failed = state.calls.iter().filter(|row| row["ok"] == false).count();
    if outcome["ok"] == true && failed != 0 {
        outcome = failure(
            "COMPOSITION_CHILD_FAILED",
            "One or more nested tools failed. Inspect calls and emitted output.",
        );
    }
    let retain = has_owner && (!state.calls.is_empty() || state.outputs != 0);
    let Event::Retained { complete } =
        exchange(json!({"op":"retain","outcome":outcome,"calls":state.calls,
        "outputs":state.outputs,"retain":retain}))?
    else {
        return Err(DENIED);
    };
    if !complete {
        if !retain {
            return Err(DENIED);
        }
        outcome = failure(
            "COMPOSITION_OUTPUT_RETENTION_FAILED",
            "Complete composition output could not be retained. Inspect the returned effects and receipts before retrying.",
        );
    }
    let mut body = json!({"outcome":outcome,"calls":state.calls,"outputs":state.outputs,
        "ok":outcome["ok"],"unsettledCalls":state.pending,
        "summary":format!("{} nested calls; {} failed; {} unsettled.",state.calls.len(),failed,state.pending)});
    if outcome["ok"] != true {
        body["nextAction"] = json!(
            "Already-dispatched actions are not rolled back. Inspect child receipts and current state before retrying."
        );
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(id: usize) -> Call {
        Call {
            id,
            tool: "relai_read".into(),
            bytes: 20,
            action: Some(String::new()),
            valid_object: true,
            complete: false,
            work_conflict: false,
            workspace_conflict: false,
            resolution_failed: false,
        }
    }

    #[test]
    fn same_slot_only_and_no_cross_scope_dispatch() {
        let mut state = Run::default();
        let mut denied = read(1);
        denied.work_conflict = true;
        assert!(state.admit(denied).unwrap()["deny"].is_string());
        assert!(state.calls[0].get("dispatched").is_none());
        assert!(state.admit(read(1)).is_err());
        for id in 2..=8 {
            assert!(state.admit(read(id)).unwrap()["deny"].is_null());
        }
        assert_eq!(
            state.admit(read(9)).unwrap()["errorCode"],
            "COMPOSITION_CALL_LIMIT"
        );
        assert!(state.settle(vec![]).is_err());
    }

    #[test]
    fn output_and_result_limits_are_inclusive_and_receipts_survive_rejection() {
        let mut state = Run::default();
        assert_eq!(state.emit("text", TEXT, false).unwrap()["slot"], 1);
        assert_eq!(
            state.emit("text", 1, false).unwrap()["errorCode"],
            "COMPOSITION_OUTPUT_LIMIT"
        );
        assert_eq!(
            state.emit("image", 1, false).unwrap()["errorCode"],
            "COMPOSITION_IMAGE_INVALID"
        );
        state.admit(read(1)).unwrap();
        let child = Child {
            bytes: 8 * MIB + 1,
            dispatched: true,
            tool_ok: true,
            command_failed: false,
            validation_failed: false,
            serialization_failed: false,
        };
        assert_eq!(
            state.result(1, child.clone()).unwrap()["errorCode"],
            "COMPOSITION_RESULT_LIMIT"
        );
        assert!(state.result(1, child.clone()).is_err());
        assert!(state.settle(vec![Some(child)]).is_ok());
        assert_eq!(state.calls[0]["status"], "completed");
    }
}
