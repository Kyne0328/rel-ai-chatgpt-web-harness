//! One new page in an existing, attributed Browser session. The host owns
//! page handles, stock WHATWG parsing and private page data; Rust selects a
//! single fixed operation and checks its bounded acknowledgment.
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

const DENIED: &str = "NATIVE_BROWSER_OPEN_TAB_UNAVAILABLE";
const MAX_FRAME: u64 = 1024;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Destination {
    Blank,
    Http,
    Missing,
    Malformed,
    Unsupported,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scope {
    action: String,
    workspace: String,
    #[serde(rename = "work_id")]
    work: Option<String>,
    clear_revision: Option<u64>,
    destination: Destination,
    timeout_ms: Option<f64>,
}

fn timeout(value: Option<f64>) -> u64 {
    value
        .filter(|value| value.is_finite())
        .map_or(10_000, |value| value.floor().clamp(100.0, 30_000.0) as u64)
}

impl LiveReadProfile {
    pub fn prepare_installed_browser_open_tab(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        let scope: Scope =
            serde_json::from_value(Value::Object(args)).map_err(|_| "INVALID_TOOL_ARGUMENTS")?;
        if scope.action != "open_tab"
            || scope.work.as_deref().is_some_and(|work| {
                work.is_empty() || trim(work) != work || work.encode_utf16().count() > 200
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
                    channel.browser_open_tab(
                        &scope.workspace,
                        scope.destination,
                        timeout(scope.timeout_ms),
                    )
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
    browser_open_tab: Facts,
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Facts {
    Blank {
        ordinal: u8,
    },
    Navigated {
        ordinal: u8,
        status_code: StatusCode,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum StatusCode {
    Code(u16),
    Null(()),
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    destination: Destination,
    timeout_ms: u64,
) -> ActionResult {
    // Retain stock allocation/rollback for an invalid URL: after authorizing
    // the new-page turn, direct the host to return its fixed stock error
    // without any navigation. No such turn may acknowledge success.
    let frame = json!({"version":VERSION,"requestId":id,
        "browserOpenTabRequest":{"ordinal":0,"destination":destination,"timeoutMs":timeout_ms}});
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
    let reply: Ack = serde_json::from_slice(&bytes).map_err(|_| DENIED)?;
    if reply.version != VERSION || reply.request_id != id {
        return Err(DENIED);
    }
    match (destination, reply.browser_open_tab) {
        (Destination::Blank, Facts::Blank { ordinal: 0 }) => {
            Ok(json!({"ok":true,"workspace":alias,"action":"open_tab"}))
        }
        (
            Destination::Http,
            Facts::Navigated {
                ordinal: 0,
                status_code,
            },
        ) => Ok(json!({"ok":true,"workspace":alias,"action":"open_tab","statusCode":status_code})),
        _ => Err(DENIED),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn read(destination: Destination, facts: Value) -> ActionResult {
        let reply = json!({"version":VERSION,"requestId":"inert","browserOpenTab":facts});
        let mut output = Vec::new();
        let value = run(
            &mut Cursor::new(format!("{reply}\n")),
            &mut output,
            "inert",
            "app",
            destination,
            100,
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&output).unwrap(),
            json!({"version":VERSION,"requestId":"inert","browserOpenTabRequest":{"ordinal":0,"destination":destination,"timeoutMs":100}})
        );
        value
    }

    #[test]
    fn blank_and_navigation_results_preserve_distinct_stock_shapes() {
        assert_eq!(
            read(Destination::Blank, json!({"ordinal":0,"kind":"blank"})).unwrap(),
            json!({"ok":true,"workspace":"app","action":"open_tab"})
        );
        for status in [json!(204), Value::Null] {
            assert_eq!(
                read(
                    Destination::Http,
                    json!({"ordinal":0,"kind":"navigated","statusCode":status})
                )
                .unwrap(),
                json!({"ok":true,"workspace":"app","action":"open_tab","statusCode":status})
            );
        }
        assert_eq!(
            [
                timeout(None),
                timeout(Some(3.0)),
                timeout(Some(101.9)),
                timeout(Some(90_000.0))
            ],
            [10_000, 100, 101, 30_000]
        );
    }

    #[test]
    fn only_the_exact_requested_turn_can_acknowledge_one_effect() {
        for bad in [
            json!({"ordinal":1,"kind":"navigated","statusCode":204}),
            json!({"ordinal":0,"kind":"navigated"}),
            json!({"ordinal":0,"kind":"navigated","statusCode":-1}),
            json!({"ordinal":0,"kind":"navigated","statusCode":204,"url":"not admitted"}),
            json!({"ordinal":0,"kind":"blank"}),
            json!({"ordinal":0,"kind":"navigated","statusCode":204,"text":"x".repeat(1100)}),
        ] {
            assert_eq!(read(Destination::Http, bad), Err(DENIED));
        }
        for bad in [
            Destination::Missing,
            Destination::Malformed,
            Destination::Unsupported,
        ] {
            assert_eq!(
                read(
                    bad,
                    json!({"ordinal":0,"kind":"navigated","statusCode":204})
                ),
                Err(DENIED)
            );
        }
    }
}
