//! Execute one already-attributed UI teardown. The service retains the
//! opaque browser/session and the shared task-cleanup promise.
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

const DENIED: &str = "NATIVE_UI_STOP_UNAVAILABLE";
const MAX_FRAME: u64 = 4096;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scope {
    action: String,
    workspace: String,
    #[serde(rename = "work_id")]
    work: Option<String>,
    clear_revision: Option<u64>,
}

impl LiveReadProfile {
    pub fn prepare_installed_ui_stop(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        let scope: Scope =
            serde_json::from_value(Value::Object(args)).map_err(|_| "INVALID_TOOL_ARGUMENTS")?;
        if scope.action != "stop"
            || scope.work.as_deref().is_some_and(|id| trim(id).is_empty())
            || scope.work.is_some() != scope.clear_revision.is_some()
        {
            return Err("INVALID_TOOL_ARGUMENTS");
        }
        if !relai_work::read_authority::fingerprint_valid(principal)
            || !aliases.contains(&scope.workspace)
        {
            return Err("AUTHORIZATION_DENIED");
        }
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope: InstalledPreparedScope {
                workspace_alias: scope.workspace.clone(),
                work_id: scope.work,
                work_phase: WorkPhase::Host,
                clear_revision: scope.clear_revision,
            },
            execute: Box::new(move |_, channel| {
                self.with_verified_state(|_, _, config| {
                    // The original authenticated Work turn remains the only writer.
                    if !config["workspaces"]
                        .get(&scope.workspace)
                        .is_some_and(Value::is_object)
                    {
                        return Err(DENIED);
                    }
                    channel.started()?;
                    channel.ui_stop(&scope.workspace)
                })
            }),
        }))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Host {
    version: u8,
    request_id: String,
    ui_stop: Facts,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Facts {
    ordinal: u8,
    kind: State,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
enum State {
    Open,
    Closing,
    Closed,
    Failed,
}

fn exchange(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    ordinal: u8,
    kind: &str,
) -> Result<State, &'static str> {
    let frame =
        json!({"version":VERSION,"requestId":id,"uiStopRequest":{"ordinal":ordinal,"kind":kind}});
    if !write_stdio_reply(output, &frame, true).map_err(|_| DENIED)? {
        return Err(DENIED);
    }
    let mut bytes = Vec::new();
    let n = input
        .by_ref()
        .take(MAX_FRAME + 1)
        .read_until(b'\n', &mut bytes)
        .map_err(|_| DENIED)?;
    if n as u64 > MAX_FRAME || !bytes.ends_with(b"\n") {
        return Err(DENIED);
    }
    let reply: Host = serde_json::from_slice(&bytes).map_err(|_| DENIED)?;
    if reply.version != VERSION || reply.request_id != id {
        return Err(DENIED);
    }
    if reply.ui_stop.ordinal != ordinal {
        return Err(DENIED);
    }
    Ok(reply.ui_stop.kind)
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
) -> ActionResult {
    let operation = match exchange(input, output, id, 0, "observe")? {
        State::Open => "close",
        State::Closing => "join",
        _ => return Err(DENIED),
    };
    match exchange(input, output, id, 1, operation)? {
        State::Closed => {
            Ok(json!({"ok":true,"workspace":alias,"action":"stop","status":"stopped"}))
        }
        State::Failed => {
            Ok(json!({"ok":false,"workspace":alias,"action":"stop","closeFailed":true}))
        }
        _ => Err(DENIED),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(id: &str, ordinal: u8, kind: &str) -> String {
        format!(
            "{}\n",
            json!({"version":VERSION,"requestId":id,"uiStop":{"ordinal":ordinal,"kind":kind}})
        )
    }

    #[test]
    fn one_close_or_join_after_attributed_observation() {
        for (state, command, result, expected) in [
            (
                "open",
                "close",
                "closed",
                json!({"ok":true,"workspace":"w","action":"stop","status":"stopped"}),
            ),
            (
                "closing",
                "join",
                "failed",
                json!({"ok":false,"workspace":"w","action":"stop","closeFailed":true}),
            ),
        ] {
            let frames = reply("id", 0, state) + &reply("id", 1, result);
            let mut output = Vec::new();
            assert_eq!(
                run(&mut frames.as_bytes(), &mut output, "id", "w"),
                Ok(expected)
            );
            let requests: Vec<Value> = std::str::from_utf8(&output)
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str::<Value>(line).unwrap()["uiStopRequest"].clone())
                .collect();
            assert_eq!(
                requests,
                [
                    json!({"ordinal":0,"kind":"observe"}),
                    json!({"ordinal":1,"kind":command})
                ]
            );
        }
    }

    #[test]
    fn private_slots_foreign_turns_and_incomplete_acknowledgements_fail_closed() {
        let first = reply("id", 0, "open");
        for frames in [
            reply("foreign", 0, "open"),
            reply("id", 0, "closed"),
            first.replace("\"open\"", "\"open\",\"sessionId\":\"private\""),
            first.clone() + &reply("id", 0, "closed"),
            first.clone() + &reply("id", 1, "closing"),
            first.clone()
                + &reply("id", 1, "closed").replace("\"closed\"", "\"closed\",\"ordinal\":1"),
            first.clone() + reply("id", 1, "closed").trim_end(),
            first.clone() + &" ".repeat(MAX_FRAME as usize) + &reply("id", 1, "closed"),
        ] {
            assert_eq!(
                run(&mut frames.as_bytes(), &mut Vec::new(), "id", "w"),
                Err(DENIED)
            );
        }
    }
}
