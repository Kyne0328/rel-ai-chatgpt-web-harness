//! Resume can release only the same authenticated browser handoff. The host
//! retains the session, Work attribution and user handoff identity and time;
//! only a closed decision and acknowledgment cross the installed channel.
use super::{
    ActionResult, InstalledAction, InstalledPreparedAction, InstalledPreparedScope, VERSION,
    WorkPhase,
};
use crate::{frames::write_stdio_reply, live_read::LiveReadProfile};
use relai_config_domain::config::trim;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeSet,
    io::{BufRead, Read, Write},
};

const DENIED: &str = "NATIVE_BROWSER_RESUME_UNAVAILABLE";
const MAX_FRAME: u64 = 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scope {
    action: String,
    workspace: String,
    #[serde(rename = "work_id")]
    work: Option<String>,
    clear_revision: Option<u64>,
    released: bool,
    handoff: bool,
    expired: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Turn {
    AlreadyAi,
    ActiveHandoff,
    ReleasedHandoff,
}

impl Scope {
    fn turn(&self) -> Result<Turn, &'static str> {
        match (self.released, self.handoff, self.expired) {
            (false, false, false) => Ok(Turn::AlreadyAi),
            (false, true, false) => Ok(Turn::ActiveHandoff),
            // Releasing an ended Work's active handoff never reacquires it,
            // even after its AI-resume deadline while the Work was running.
            (true, true, false) => Ok(Turn::ReleasedHandoff),
            (false, true, true) => Err("BROWSER_HANDOFF_EXPIRED"),
            (true, false, false) => Err("BROWSER_SESSION_REQUIRES_START"),
            _ => Err("INVALID_TOOL_ARGUMENTS"),
        }
    }
}

impl LiveReadProfile {
    pub fn prepare_installed_browser_resume(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        let scope: Scope =
            serde_json::from_value(Value::Object(args)).map_err(|_| "INVALID_TOOL_ARGUMENTS")?;
        if scope.action != "resume"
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
        let decision = scope.turn();
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope: InstalledPreparedScope {
                workspace_alias: scope.workspace.clone(),
                work_id: scope.work,
                work_phase: WorkPhase::Host,
                clear_revision: scope.clear_revision,
            },
            execute: Box::new(move |_, channel| {
                self.with_verified_state(|_, _, config| {
                    if !config["workspaces"]
                        .get(&scope.workspace)
                        .is_some_and(Value::is_object)
                    {
                        return Err(DENIED);
                    }
                    let turn = decision?;
                    channel.started()?;
                    channel.browser_resume(&scope.workspace, turn)
                })
            }),
        }))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Ack {
    version: u8,
    request_id: String,
    browser_resume: Applied,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Applied {
    ordinal: u8,
    turn: Turn,
    control: Control,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Control {
    Ai,
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    turn: Turn,
) -> ActionResult {
    let frame = json!({"version":VERSION,"requestId":id,
        "browserResumeRequest":{"ordinal":0,"turn":turn}});
    if !write_stdio_reply(output, &frame, true).map_err(|_| DENIED)? {
        return Err(DENIED);
    }
    let mut bytes = Vec::new();
    let size = input
        .by_ref()
        .take(MAX_FRAME + 1)
        .read_until(b'\n', &mut bytes)
        .map_err(|_| DENIED)?;
    if size as u64 > MAX_FRAME || !bytes.ends_with(b"\n") {
        return Err(DENIED);
    }
    let Ack {
        version,
        request_id,
        browser_resume:
            Applied {
                ordinal,
                turn: got,
                control: Control::Ai,
            },
    } = serde_json::from_slice(&bytes).map_err(|_| DENIED)?;
    if version != VERSION || request_id != id || ordinal != 0 || got != turn {
        return Err(DENIED);
    }
    Ok(json!({"ok":true,"workspace":alias,"action":"resume","status":"ready"}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn scope(released: bool, handoff: bool, expired: bool) -> Scope {
        Scope {
            action: "resume".to_owned(),
            workspace: "app".to_owned(),
            work: None,
            clear_revision: None,
            released,
            handoff,
            expired,
        }
    }

    #[test]
    fn retains_exact_running_and_released_handoff_policy() {
        assert_eq!(scope(false, false, false).turn(), Ok(Turn::AlreadyAi));
        assert_eq!(scope(false, true, false).turn(), Ok(Turn::ActiveHandoff));
        assert_eq!(scope(true, true, false).turn(), Ok(Turn::ReleasedHandoff));
        assert_eq!(
            scope(true, false, false).turn(),
            Err("BROWSER_SESSION_REQUIRES_START")
        );
        assert_eq!(
            scope(false, true, true).turn(),
            Err("BROWSER_HANDOFF_EXPIRED")
        );
        assert_eq!(
            scope(false, false, true).turn(),
            Err("INVALID_TOOL_ARGUMENTS")
        );
        assert_eq!(
            scope(true, true, true).turn(),
            Err("INVALID_TOOL_ARGUMENTS")
        );
    }

    fn read(turn: Turn, facts: Value) -> ActionResult {
        let reply = json!({"version":VERSION,"requestId":"inert","browserResume":facts});
        let mut output = Vec::new();
        let result = run(
            &mut Cursor::new(format!("{reply}\n")),
            &mut output,
            "inert",
            "app",
            turn,
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&output).unwrap(),
            json!({"version":VERSION,"requestId":"inert","browserResumeRequest":{"ordinal":0,"turn":turn}})
        );
        result
    }

    #[test]
    fn one_same_turn_acknowledgment_without_handoff_data() {
        for turn in [Turn::AlreadyAi, Turn::ActiveHandoff, Turn::ReleasedHandoff] {
            assert_eq!(
                read(turn, json!({"ordinal":0,"turn":turn,"control":"ai"})).unwrap(),
                json!({"ok":true,"workspace":"app","action":"resume","status":"ready"})
            );
        }
        for bad in [
            json!({"ordinal":1,"turn":"activeHandoff","control":"ai"}),
            json!({"ordinal":0,"turn":"releasedHandoff","control":"ai"}),
            json!({"ordinal":0,"turn":"activeHandoff","control":"user"}),
            json!({"ordinal":0,"turn":"activeHandoff"}),
            json!({"ordinal":0,"turn":"activeHandoff","control":"ai","private":"x".repeat(1100)}),
        ] {
            assert_eq!(read(Turn::ActiveHandoff, bad), Err(DENIED));
        }
    }
}
