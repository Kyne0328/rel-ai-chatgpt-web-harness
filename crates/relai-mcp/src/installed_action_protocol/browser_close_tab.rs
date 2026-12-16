//! One installed close of an already attributed browser tab. The host owns
//! the browser handle and state registry; no page ID or automation data goes
//! to this action child.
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

const DENIED: &str = "NATIVE_BROWSER_CLOSE_TAB_UNAVAILABLE";
const MAX_FRAME: u64 = 1024;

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
    pub fn prepare_installed_browser_close_tab(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        let scope: Scope =
            serde_json::from_value(Value::Object(args)).map_err(|_| "INVALID_TOOL_ARGUMENTS")?;
        if scope.action != "close_tab"
            || scope.work.as_deref().is_some_and(|id| {
                id.is_empty() || trim(id) != id || id.encode_utf16().count() > 200
            })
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
                    if !config["workspaces"]
                        .get(&scope.workspace)
                        .is_some_and(Value::is_object)
                    {
                        return Err(DENIED);
                    }
                    channel.started()?;
                    channel.browser_close_tab(&scope.workspace)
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
    browser_close_tab: Facts,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Facts {
    ordinal: u8,
    closed: bool,
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
) -> ActionResult {
    let frame = json!({"version":VERSION,"requestId":id,"browserCloseTabRequest":{"ordinal":0}});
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
    let received: Host = serde_json::from_slice(&bytes).map_err(|_| DENIED)?;
    if received.version != VERSION
        || received.request_id != id
        || received.browser_close_tab.ordinal != 0
    {
        return Err(DENIED);
    }
    Ok(if received.browser_close_tab.closed {
        json!({"ok":true,"workspace":alias,"action":"close_tab","status":"closed"})
    } else {
        json!({"ok":false,"workspace":alias,"action":"close_tab","closeFailed":true})
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn only_the_matching_bounded_boolean_receipt_completes_one_close() {
        let receive = |reply: Value, newline: bool| {
            let mut since = Vec::new();
            let wire = if newline {
                format!("{reply}\n")
            } else {
                reply.to_string()
            };
            let result = run(&mut Cursor::new(wire), &mut since, "owned", "workspace");
            assert_eq!(
                serde_json::from_slice::<Value>(&since).unwrap(),
                json!({"version":VERSION,"requestId":"owned","browserCloseTabRequest":{"ordinal":0}})
            );
            result
        };
        let frame =
            |facts: Value| json!({"version":VERSION,"requestId":"owned","browserCloseTab":facts});
        let positive = frame(json!({"ordinal":0,"closed":true}));
        assert_eq!(
            receive(positive.clone(), true).unwrap(),
            json!({"ok":true,"workspace":"workspace","action":"close_tab","status":"closed"})
        );
        assert_eq!(
            receive(frame(json!({"ordinal":0,"closed":false})), true).unwrap(),
            json!({"ok":false,"workspace":"workspace","action":"close_tab","closeFailed":true})
        );
        assert_eq!(receive(positive.clone(), false), Err(DENIED));
        let mut wrong = positive;
        wrong["requestId"] = json!("wrong");
        assert_eq!(receive(wrong, true), Err(DENIED));
        for facts in [
            json!({"ordinal":1,"closed":true}),
            json!({"ordinal":0,"closed":"true"}),
            json!({"ordinal":0,"closed":true,"tabId":"foreign"}),
            json!({"ordinal":0,"closed":true,"tabId":"x".repeat(1200)}),
        ] {
            assert_eq!(receive(frame(facts), true), Err(DENIED));
        }
    }
}
