//! A Browser interaction gets one fixed operation on an already attributed
//! tab. The browser host retains the locator, frame, keys, text and page data.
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

const DENIED: &str = "NATIVE_BROWSER_INTERACT_UNAVAILABLE";
const MAX_FRAME: u64 = 1024;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Verb {
    Click,
    Fill,
    Press,
    Select,
    Hover,
    Wait,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Target {
    Role,
    Text,
    Label,
    Placeholder,
    Testid,
    Css,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Frame {
    Name,
    Url,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum WaitState {
    Visible,
    Hidden,
    Attached,
    Detached,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scope {
    action: String,
    workspace: String,
    #[serde(rename = "work_id")]
    work: Option<String>,
    clear_revision: Option<u64>,
    interaction: Verb,
    by: Target,
    #[serde(deserialize_with = "Option::deserialize")]
    frame: Option<Frame>,
    #[serde(deserialize_with = "Option::deserialize")]
    state: Option<WaitState>,
    #[serde(deserialize_with = "Option::deserialize")]
    operand_present: Option<bool>,
    timeout_ms: Option<f64>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Order {
    ordinal: u8,
    interaction: Verb,
    by: Target,
    #[serde(deserialize_with = "Option::deserialize")]
    frame: Option<Frame>,
    #[serde(deserialize_with = "Option::deserialize")]
    state: Option<WaitState>,
    #[serde(deserialize_with = "Option::deserialize")]
    operand_present: Option<bool>,
    timeout_ms: u64,
}

fn timeout(value: Option<f64>) -> u64 {
    value
        .filter(|value| value.is_finite())
        .map_or(10_000, |value| value.floor().clamp(100.0, 30_000.0) as u64)
}

impl Scope {
    fn order(&self) -> Result<Order, &'static str> {
        if (self.state.is_some() && self.interaction != Verb::Wait)
            || self.operand_present.is_some()
                != matches!(self.interaction, Verb::Press | Verb::Select)
        {
            return Err("INVALID_TOOL_ARGUMENTS");
        }
        Ok(Order {
            ordinal: 0,
            interaction: self.interaction,
            by: self.by,
            frame: self.frame,
            state: (self.interaction == Verb::Wait)
                .then_some(self.state.unwrap_or(WaitState::Visible)),
            operand_present: self.operand_present,
            timeout_ms: timeout(self.timeout_ms),
        })
    }
}

impl LiveReadProfile {
    pub fn prepare_installed_browser_interact(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        let scope: Scope =
            serde_json::from_value(Value::Object(args)).map_err(|_| "INVALID_TOOL_ARGUMENTS")?;
        if scope.action != "interact"
            || scope
                .work
                .as_deref()
                .is_some_and(|work| trim(work).is_empty())
            || scope.work.is_some() != scope.clear_revision.is_some()
        {
            return Err("INVALID_TOOL_ARGUMENTS");
        }
        if !relai_work::read_authority::fingerprint_valid(principal)
            || !aliases.contains(&scope.workspace)
        {
            return Err("AUTHORIZATION_DENIED");
        }
        let order = scope.order()?;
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
                    channel.browser_interact(&scope.workspace, order)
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
    browser_interact: Order,
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    order: Order,
) -> ActionResult {
    // An absent required operand is sent as a fact, never as input. The
    // generic driver preserves stock locator-before-missing-operand errors;
    // the Rust owner cannot acknowledge success for that turn.
    let frame = json!({"version":VERSION,"requestId":id,"browserInteractRequest":order});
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
    let ack: Ack = serde_json::from_slice(&bytes).map_err(|_| DENIED)?;
    if ack.version != VERSION
        || ack.request_id != id
        || ack.browser_interact != order
        || order.operand_present == Some(false)
    {
        return Err(DENIED);
    }
    Ok(json!({"ok":true,"workspace":alias,"action":"interact","interaction":order.interaction}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn exchange(order: Order, ack: Value) -> ActionResult {
        let reply = json!({"version":VERSION,"requestId":"inert","browserInteract":ack});
        let mut output = Vec::new();
        let value = run(
            &mut Cursor::new(format!("{reply}\n")),
            &mut output,
            "inert",
            "app",
            order,
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&output).unwrap(),
            json!({"version":VERSION,"requestId":"inert","browserInteractRequest":order})
        );
        value
    }

    #[test]
    fn six_verbs_targets_and_both_frame_kinds_preserve_stock_defaults() {
        for (verb, by, frame) in [
            ("click", "role", json!("name")),
            ("fill", "label", json!("url")),
            ("press", "placeholder", Value::Null),
            ("select", "css", json!("name")),
            ("hover", "testid", Value::Null),
            ("wait", "text", Value::Null),
        ] {
            let scope: Scope =
                serde_json::from_value(json!({"workspace":"app","action":"interact",
                "work_id":null,"clearRevision":null,"interaction":verb,"by":by,"frame":frame,
                "state":null,"operandPresent":matches!(verb,"press"|"select").then_some(true),
                "timeoutMs":100.8}))
                .unwrap();
            let order = scope.order().unwrap();
            assert_eq!(order.timeout_ms, 100);
            assert_eq!(order.state, (verb == "wait").then_some(WaitState::Visible));
            assert_eq!(exchange(order, json!(order)).unwrap()["interaction"], verb);
        }
        assert_eq!(timeout(None), 10_000);
        assert_eq!(timeout(Some(99_000.0)), 30_000);
    }

    #[test]
    fn mismatched_order_and_missing_operand_cannot_acknowledge_success() {
        let order = Order {
            ordinal: 0,
            interaction: Verb::Press,
            by: Target::Role,
            frame: Some(Frame::Url),
            state: None,
            operand_present: Some(true),
            timeout_ms: 500,
        };
        for (key, bad) in [
            ("ordinal", json!(1)),
            ("interaction", json!("click")),
            ("by", json!("css")),
            ("frame", json!("name")),
            ("state", json!("visible")),
            ("operandPresent", Value::Null),
            ("timeoutMs", json!(501)),
            ("target", json!("private")),
            ("input", json!("x".repeat(1200))),
        ] {
            let mut ack = json!(order);
            ack[key] = bad;
            assert_eq!(exchange(order, ack), Err(DENIED));
        }
        let missing = Order {
            operand_present: Some(false),
            ..order
        };
        assert_eq!(exchange(missing, json!(missing)), Err(DENIED));
    }
}
