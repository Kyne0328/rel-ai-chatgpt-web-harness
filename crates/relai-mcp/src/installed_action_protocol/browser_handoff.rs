//! Handoff yields the exact attributed tab to its real user. The host owns
//! the original browser and deadline. No browser input, URL, locator,
//! credential, approval claim, or returned page data crosses this channel.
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

const DENIED: &str = "NATIVE_BROWSER_HANDOFF_UNAVAILABLE";
const MAX_FRAME: u64 = 1024;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Reason {
    SignIn,
    Mfa,
    Captcha,
    UserInput,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Prior {
    None,
    Active,
    Expired,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Turn {
    Keep,
    Create,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Order {
    ordinal: u8,
    turn: Turn,
    reason: Reason,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scope {
    action: String,
    workspace: String,
    #[serde(rename = "work_id")]
    work: Option<String>,
    clear_revision: Option<u64>,
    prior: Prior,
    reason: Reason,
}

impl Scope {
    fn order(&self) -> Order {
        Order {
            ordinal: 0,
            reason: self.reason,
            turn: match self.prior {
                Prior::Active => Turn::Keep,
                Prior::None | Prior::Expired => Turn::Create,
            },
        }
    }
}

impl LiveReadProfile {
    pub fn prepare_installed_browser_handoff(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        let scope: Scope =
            serde_json::from_value(Value::Object(args)).map_err(|_| "INVALID_TOOL_ARGUMENTS")?;
        if scope.action != "handoff"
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
        let order = scope.order();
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
                    channel.browser_handoff(&scope.workspace, order)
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
    browser_handoff: Applied,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Applied {
    order: Order,
    control: Control,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Control {
    User,
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    order: Order,
) -> ActionResult {
    let frame = json!({"version":VERSION,"requestId":id,"browserHandoffRequest":order});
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
        browser_handoff:
            Applied {
                order: got,
                control: Control::User,
            },
    } = serde_json::from_slice(&bytes).map_err(|_| DENIED)?;
    if version != VERSION || request_id != id || got != order {
        return Err(DENIED);
    }
    Ok(json!({"ok":true,"workspace":alias,"action":"handoff","status":"user_input_required"}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn read(order: Order, facts: Value) -> ActionResult {
        let reply = json!({"version":VERSION,"requestId":"inert","browserHandoff":facts});
        let mut output = Vec::new();
        let result = run(
            &mut Cursor::new(format!("{reply}\n")),
            &mut output,
            "inert",
            "app",
            order,
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&output).unwrap(),
            json!({"version":VERSION,"requestId":"inert","browserHandoffRequest":order})
        );
        result
    }

    #[test]
    fn all_stock_handoff_reasons_and_refresh_policy_are_closed() {
        for reason in ["sign_in", "mfa", "captcha", "user_input"] {
            for (prior, turn) in [
                ("none", Turn::Create),
                ("active", Turn::Keep),
                ("expired", Turn::Create),
            ] {
                let scope: Scope =
                    serde_json::from_value(json!({"action":"handoff","workspace":"app",
                    "work_id":null,"clearRevision":null,"prior":prior,"reason":reason}))
                    .unwrap();
                let order = scope.order();
                assert_eq!(order.turn, turn);
                assert_eq!(
                    read(order, json!({"order":order,"control":"user"})).unwrap(),
                    json!({"ok":true,"workspace":"app","action":"handoff","status":"user_input_required"})
                );
            }
        }
    }

    #[test]
    fn wrong_order_control_or_private_fields_cannot_finish() {
        let order = Order {
            ordinal: 0,
            turn: Turn::Keep,
            reason: Reason::UserInput,
        };
        for bad in [
            json!({"order":{"ordinal":0,"turn":"create","reason":"user_input"},"control":"user"}),
            json!({"order":{"ordinal":1,"turn":"keep","reason":"user_input"},"control":"user"}),
            json!({"order":{"ordinal":0,"turn":"keep","reason":"captcha"},"control":"user"}),
            json!({"order":order,"control":"ai"}),
            json!({"order":order,"control":"user","target":"private"}),
            json!({"order":order,"control":"user","private":"x".repeat(1100)}),
        ] {
            assert_eq!(read(order, bad), Err(DENIED));
        }
    }
}
