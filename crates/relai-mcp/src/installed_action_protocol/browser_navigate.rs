//! Browser Navigate: a single fixed navigation command scoped by the admitted Work turn.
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

const MAX_FRAME: u64 = 4096;

// Browser Navigate leases precisely one host-selected page. This private
// turn cannot retarget it, initiate any other driver command, or receive the
// URL, session/tab identifiers, titles, profile state, or browser response.
const NAVIGATE_DENIED: &str = "NATIVE_BROWSER_NAVIGATE_UNAVAILABLE";

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum NavigateScheme {
    Http,
    Https,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NavigateScope {
    action: String,
    workspace: String,
    #[serde(rename = "work_id")]
    work: Option<String>,
    clear_revision: Option<u64>,
    scheme: NavigateScheme,
    requested_timeout_ms: Option<f64>,
}

impl LiveReadProfile {
    pub fn prepare_installed_browser_navigate(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        let scope: NavigateScope =
            serde_json::from_value(Value::Object(args)).map_err(|_| "INVALID_TOOL_ARGUMENTS")?;
        if scope.action != "navigate"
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
        let timeout = match scope.scheme {
            NavigateScheme::Http | NavigateScheme::Https => {
                navigate_timeout(scope.requested_timeout_ms)
            }
        };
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
                        return Err(NAVIGATE_DENIED);
                    }
                    channel.started()?;
                    channel.browser_navigate(&scope.workspace, timeout)
                })
            }),
        }))
    }
}

fn navigate_timeout(requested: Option<f64>) -> u64 {
    requested
        .filter(|value| value.is_finite())
        .map_or(10_000, |value| value.floor().clamp(100.0, 30_000.0) as u64)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NavigateHost {
    version: u8,
    request_id: String,
    browser_navigate: NavigateFacts,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NavigateFacts {
    ordinal: u8,
    kind: NavigateOutcome,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum NavigateOutcome {
    Completed,
    Failed,
}

pub(super) fn navigate(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    timeout: u64,
) -> ActionResult {
    let frame = json!({"version":VERSION,"requestId":id,"browserNavigateRequest":{"ordinal":0,"timeoutMs":timeout}});
    if !write_stdio_reply(output, &frame, true).map_err(|_| NAVIGATE_DENIED)? {
        return Err(NAVIGATE_DENIED);
    }
    let mut bytes = Vec::new();
    let n = input
        .by_ref()
        .take(MAX_FRAME + 1)
        .read_until(b'\n', &mut bytes)
        .map_err(|_| NAVIGATE_DENIED)?;
    if n as u64 > MAX_FRAME || !bytes.ends_with(b"\n") {
        return Err(NAVIGATE_DENIED);
    }
    let host: NavigateHost = serde_json::from_slice(&bytes).map_err(|_| NAVIGATE_DENIED)?;
    if host.version != VERSION || host.request_id != id || host.browser_navigate.ordinal != 0 {
        return Err(NAVIGATE_DENIED);
    }
    match host.browser_navigate.kind {
        NavigateOutcome::Completed => {
            Ok(json!({"ok":true,"action":"navigate","workspace":alias,"slot":0}))
        }
        NavigateOutcome::Failed => {
            Ok(json!({"ok":false,"action":"navigate","workspace":alias,"observationFailed":true}))
        }
    }
}

#[cfg(test)]
mod navigate_tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn timeout_preserves_stock_clamp_and_transport_cannot_select_page() {
        for (input, expected) in [
            (None, 10_000),
            (Some(-1.0), 100),
            (Some(1_234.99), 1_234),
            (Some(f64::MAX), 30_000),
            (Some(f64::NAN), 10_000),
        ] {
            assert_eq!(navigate_timeout(input), expected);
        }
        let scope = json!({"action":"navigate","workspace":"repo","scheme":"http"});
        assert!(serde_json::from_value::<NavigateScope>(scope.clone()).is_ok());
        for (key, value) in [
            ("scheme", json!("file")),
            ("scheme", json!("ws")),
            ("url", json!("unused")),
            ("tabId", json!("tab_unused")),
            ("status", json!(200)),
        ] {
            let mut bad = scope.clone();
            bad[key] = value;
            assert!(serde_json::from_value::<NavigateScope>(bad).is_err());
        }
    }

    #[test]
    fn bound_slot_publishes_only_after_matched_driver_completion() {
        fn invoke(facts: Value, reply_id: &str) -> ActionResult {
            let frame = json!({"version":VERSION,"requestId":reply_id,"browserNavigate":facts});
            let mut output = Vec::new();
            let result = navigate(
                &mut Cursor::new(format!("{frame}\n")),
                &mut output,
                "navigate-fixture",
                "repo",
                1100,
            );
            assert_eq!(
                serde_json::from_slice::<Value>(&output).unwrap(),
                json!({"version":VERSION,"requestId":"navigate-fixture",
                    "browserNavigateRequest":{"ordinal":0,"timeoutMs":1100}})
            );
            result
        }
        let done = json!({"kind":"completed","ordinal":0});
        assert_eq!(
            invoke(done.clone(), "navigate-fixture").unwrap(),
            json!({"ok":true,"action":"navigate","workspace":"repo","slot":0})
        );
        let failed = json!({"kind":"failed","ordinal":0});
        assert_eq!(
            invoke(failed, "navigate-fixture").unwrap(),
            json!({"ok":false,"action":"navigate","workspace":"repo","observationFailed":true})
        );
        assert!(invoke(done, "different").is_err());
        for bad in [
            json!({"kind":"completed","ordinal":1}),
            json!({"kind":"completed","ordinal":0,"url":"unexpected"}),
            json!({"kind":"failed","ordinal":0,"error":"unexpected"}),
        ] {
            assert!(invoke(bad, "navigate-fixture").is_err());
        }
    }
}
