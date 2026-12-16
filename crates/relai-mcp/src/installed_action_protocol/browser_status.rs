//! The service owns Playwright resources and private display strings. This
//! action sees only a bounded, already attributed set of ordinal slots.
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

const DENIED: &str = "NATIVE_BROWSER_STATUS_UNAVAILABLE";
const MAX_SESSIONS: usize = 8;
const MAX_TABS: usize = 8;
const MAX_FRAME: u64 = 4096;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scope {
    action: String,
    workspace: String,
    #[serde(rename = "work_id")]
    work: Option<String>,
    clear_revision: Option<u64>,
    detail: bool,
}

impl LiveReadProfile {
    pub fn prepare_installed_browser_stop(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct StopScope {
            action: String,
            workspace: String,
            #[serde(rename = "work_id")]
            work: Option<String>,
            clear_revision: Option<u64>,
        }
        let scope: StopScope =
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
                    if !config["workspaces"].get(&scope.workspace).is_some_and(Value::is_object) {
                        return Err("NATIVE_BROWSER_STOP_UNAVAILABLE");
                    }
                    channel.started()?;
                    channel.browser_stop(&scope.workspace)
                })
            }),
        }))
    }

    pub fn prepare_installed_browser_status(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        let scope: Scope =
            serde_json::from_value(Value::Object(args)).map_err(|_| "INVALID_TOOL_ARGUMENTS")?;
        if !matches!(scope.action.as_str(), "status" | "tabs")
            || (scope.action == "tabs" && !scope.detail)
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
                    channel.browser_status(&scope.workspace, &scope.action, scope.detail)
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
    browser_status: Facts,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Facts {
    Inventory {
        ordinal: u8,
        rows: Vec<Session>,
    },
    Detail {
        ordinal: u8,
        count: usize,
        active: i16,
    },
    Failed {
        ordinal: u8,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Session {
    tabs: usize,
    task: bool,
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    action: &str,
    detail: bool,
) -> ActionResult {
    let denied = match (action, detail) {
        ("status", _) => DENIED,
        ("tabs", true) => "NATIVE_BROWSER_TABS_UNAVAILABLE",
        _ => return Err("INVALID_TOOL_ARGUMENTS"),
    };
    let frame = json!({"version":VERSION,"requestId":id,"browserStatusRequest":{"ordinal":0}});
    if !write_stdio_reply(output, &frame, true).map_err(|_| denied)? {
        return Err(denied);
    }
    let mut bytes = Vec::new();
    let n = input
        .by_ref()
        .take(MAX_FRAME + 1)
        .read_until(b'\n', &mut bytes)
        .map_err(|_| denied)?;
    if n as u64 > MAX_FRAME || !bytes.ends_with(b"\n") {
        return Err(denied);
    }
    let reply: Host = serde_json::from_slice(&bytes).map_err(|_| denied)?;
    if reply.version != VERSION || reply.request_id != id {
        return Err(denied);
    }
    match reply.browser_status {
        Facts::Inventory { ordinal: 0, rows } if !detail && rows.len() <= MAX_SESSIONS => {
            let mut sessions = Vec::with_capacity(rows.len());
            for (slot, row) in rows.into_iter().enumerate() {
                if row.tabs > MAX_TABS {
                    return Err(denied);
                }
                sessions.push(json!({"slot":slot,"tabCount":row.tabs,"browserEngine":"chromium","inUse":row.task}));
            }
            Ok(
                json!({"ok":true,"action":"status","workspace":alias,"activeSessionCount":sessions.len(),"sessions":sessions}),
            )
        }
        Facts::Detail {
            ordinal: 0,
            count,
            active,
        } if detail && count <= MAX_TABS && (-1..count as i16).contains(&active) => {
            let tabs = (0..count)
                .map(|slot| json!({"slot":slot,"active":slot as i16==active}))
                .collect::<Vec<_>>();
            if action == "tabs" {
                if count > 0 && active < 0 {
                    return Err(denied);
                }
                Ok(json!({"ok":true,"action":action,"workspace":alias,"tabs":tabs,"count":count}))
            } else {
                Ok(json!({"ok":true,"action":action,"workspace":alias,"tabs":tabs}))
            }
        }
        // Only the service has the attributed exception. Never copy it into
        // the child, and never turn a failed lookup into an empty inventory.
        Facts::Failed { ordinal: 0 } => {
            Ok(json!({"ok":false,"workspace":alias,"action":action,"observationFailed":true}))
        }
        _ => Err(denied),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    fn read(detail: bool, facts: Value) -> ActionResult {
        read_action("status", detail, facts)
    }

    fn read_action(action: &str, detail: bool, facts: Value) -> ActionResult {
        let reply = json!({"version":VERSION,"requestId":"inert","browserStatus":facts});
        let mut output = Vec::new();
        let result = run(
            &mut Cursor::new(format!("{reply}\n")),
            &mut output,
            "inert",
            "work",
            action,
            detail,
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&output).unwrap(),
            json!({"version":VERSION,"requestId":"inert","browserStatusRequest":{"ordinal":0}})
        );
        result
    }

    #[test]
    fn inventory_and_detail_have_disjoint_bounded_shapes() {
        let rows = json!({"kind":"inventory","ordinal":0,"rows":[{"tabs":2,"task":true},{"tabs":0,"task":false}]});
        assert_eq!(
            read(false, rows.clone()).unwrap(),
            json!({"ok":true,"action":"status","workspace":"work","activeSessionCount":2,"sessions":[{"slot":0,"tabCount":2,"browserEngine":"chromium","inUse":true},{"slot":1,"tabCount":0,"browserEngine":"chromium","inUse":false}]})
        );
        assert!(read(true, rows).is_err());
        let detail = json!({"kind":"detail","ordinal":0,"count":2,"active":1});
        assert_eq!(
            read(true, detail.clone()).unwrap()["tabs"],
            json!([{"slot":0,"active":false},{"slot":1,"active":true}])
        );
        assert!(read(false, detail).is_err());
        assert_eq!(
            read(
                true,
                json!({"kind":"detail","ordinal":0,"count":0,"active":-1})
            )
            .unwrap()["tabs"],
            json!([])
        );
        assert_eq!(
            read(false, json!({"kind":"inventory","ordinal":0,"rows":[]})).unwrap()["activeSessionCount"],
            0
        );
        assert_eq!(
            read(true, json!({"kind":"failed","ordinal":0})).unwrap()["ok"],
            false
        );
    }

    #[test]
    fn tabs_is_not_status_or_inventory() {
        let payload = json!({"kind":"detail","ordinal":0,"count":2,"active":1});
        assert_eq!(
            read_action("tabs", true, payload).unwrap(),
            json!({"ok":true,"action":"tabs","workspace":"work","count":2,
                "tabs":[{"slot":0,"active":false},{"slot":1,"active":true}]})
        );
        assert_eq!(
            read_action(
                "tabs",
                true,
                json!({"kind":"inventory","ordinal":0,"rows":[]})
            ),
            Err("NATIVE_BROWSER_TABS_UNAVAILABLE")
        );
        assert_eq!(
            read_action(
                "tabs",
                true,
                json!({"kind":"detail","ordinal":0,"count":2,"active":-1})
            ),
            Err("NATIVE_BROWSER_TABS_UNAVAILABLE")
        );
        assert_eq!(
            read_action(
                "tabs",
                true,
                json!({"kind":"detail","ordinal":0,"count":0,"active":-1})
            )
            .unwrap(),
            json!({"ok":true,"action":"tabs","workspace":"work","count":0,"tabs":[]})
        );
        assert_eq!(
            read_action("tabs", true, json!({"kind":"failed","ordinal":0})).unwrap(),
            json!({"ok":false,"action":"tabs","workspace":"work","observationFailed":true})
        );
    }

    #[test]
    fn wrong_ordinal_oversize_private_fields_and_bad_counts_cannot_supply_a_result() {
        for facts in [
            json!({"kind":"inventory","ordinal":1,"rows":[]}),
            json!({"kind":"inventory","ordinal":0,"rows":vec![json!({"tabs":1,"task":false});9]}),
            json!({"kind":"inventory","ordinal":0,"rows":[{"tabs":9,"task":true}]}),
            json!({"kind":"inventory","ordinal":0,"rows":[{"tabs":1,"task":false,"url":"ignored"}]}),
            json!({"kind":"inventory","ordinal":0,"rows":[],"sessionId":"private"}),
            json!({"kind":"failed","ordinal":0,"reason":"x".repeat(5000)}),
        ] {
            assert!(read(false, facts).is_err());
        }
        for (count, active) in [(9, 0), (1, 1), (1, -2), (0, 0)] {
            assert!(
                read(
                    true,
                    json!({"kind":"detail","ordinal":0,"count":count,"active":active})
                )
                .is_err()
            );
        }
    }
}
