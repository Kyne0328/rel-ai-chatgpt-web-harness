//! One authored turn for an existing Browser host to launch or reuse the
//! attributed session. The wire never contains URLs, cookies or profile paths.
use super::{
    ActionResult, InstalledAction, InstalledPreparedAction, InstalledPreparedScope, VERSION,
    WorkPhase,
    ui_stop::{start_dimension, ui_timeout},
};
use crate::{frames::write_stdio_reply, live_read::LiveReadProfile};
use relai_config_domain::config::trim;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeSet,
    io::{BufRead, Read, Write},
};

const DENIED: &str = "NATIVE_BROWSER_START_UNAVAILABLE";
const INVALID: &str = "INVALID_TOOL_ARGUMENTS";
const MAX_FRAME: u64 = 4096;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Profile {
    Persistent,
    Ephemeral,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Scheme {
    None,
    Http,
    Https,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scope {
    action: String,
    workspace: String,
    #[serde(rename = "work_id")]
    work: Option<String>,
    clear_revision: Option<u64>,
    profile: Profile,
    scheme: Scheme,
    #[serde(rename = "ignoreHTTPSErrors")]
    ignore_https_errors: bool,
}

pub struct Order {
    size: [u16; 2],
    timeout: u64,
    profile: Profile,
    scheme: Scheme,
    ignore_https_errors: bool,
}

impl LiveReadProfile {
    pub fn prepare_installed_browser_start(
        self,
        mut args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        let size = [
            start_dimension(&mut args, "width", 320, 3840, 1440)?,
            start_dimension(&mut args, "height", 240, 2160, 900)?,
        ];
        let timeout = ui_timeout(&mut args)?;
        let scope: Scope = serde_json::from_value(Value::Object(args)).map_err(|_| INVALID)?;
        if scope.action != "start"
            || scope.work.as_deref().is_some_and(|id| trim(id).is_empty())
            || scope.work.is_some() != scope.clear_revision.is_some()
        {
            return Err(INVALID);
        }
        if !relai_work::read_authority::fingerprint_valid(principal)
            || !aliases.contains(&scope.workspace)
        {
            return Err("AUTHORIZATION_DENIED");
        }
        let order = Order {
            size,
            timeout,
            profile: scope.profile,
            scheme: scope.scheme,
            ignore_https_errors: scope.ignore_https_errors,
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
                        return Err(DENIED);
                    }
                    channel.started()?;
                    channel.browser_start(&scope.workspace, order)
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
    browser_start: Facts,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Facts {
    ordinal: u8,
    reused: bool,
    has_status: bool,
    status_code: Value,
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    order: Order,
) -> ActionResult {
    let frame = json!({"version":VERSION,"requestId":id,"browserStartRequest":{
        "ordinal":0,"width":order.size[0],"height":order.size[1],"timeoutMs":order.timeout,
        "profile":order.profile,"scheme":order.scheme,"ignoreHTTPSErrors":order.ignore_https_errors}});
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
    let facts = reply.browser_start;
    if reply.version != VERSION
        || reply.request_id != id
        || facts.ordinal != 0
        || (!facts.status_code.is_null()
            && (!facts.has_status
                || facts
                    .status_code
                    .as_u64()
                    .and_then(|value| u16::try_from(value).ok())
                    .is_none()))
    {
        return Err(DENIED);
    }
    let mut result = json!({"ok":true,"workspace":alias,"action":"start",
        "profile":order.profile,"browserEngine":"chromium"});
    if facts.reused {
        result["reused"] = json!(true);
    } else {
        result["viewport"] = json!({"width":order.size[0],"height":order.size[1]});
    }
    if facts.has_status {
        result["statusCode"] = facts.status_code;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn observe(facts: &Value, key: &str, id: &str) -> ActionResult {
        let mut output = Vec::new();
        let reply = json!({"version":VERSION,"requestId":id,(key):facts});
        let result = run(
            &mut Cursor::new(format!("{reply}\n")),
            &mut output,
            "inert",
            "work",
            Order {
                size: [801, 600],
                timeout: 2500,
                profile: Profile::Persistent,
                scheme: Scheme::Http,
                ignore_https_errors: false,
            },
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&output).unwrap(),
            json!({"version":VERSION,"requestId":"inert","browserStartRequest":{"ordinal":0,
                "width":801,"height":600,"timeoutMs":2500,"profile":"persistent","scheme":"http","ignoreHTTPSErrors":false}})
        );
        result
    }

    #[test]
    fn confirms_only_the_matched_bounded_browser_launch_or_reuse() {
        let launched = json!({"ordinal":0,"reused":false,"hasStatus":true,"statusCode":200});
        let reused = json!({"ordinal":0,"reused":true,"hasStatus":false,"statusCode":null});
        assert_eq!(
            observe(&launched, "browserStart", "inert").unwrap(),
            json!({"ok":true,"workspace":"work","action":"start","profile":"persistent","browserEngine":"chromium",
                "viewport":{"width":801,"height":600},"statusCode":200})
        );
        assert_eq!(
            observe(&reused, "browserStart", "inert").unwrap(),
            json!({"ok":true,"workspace":"work","action":"start","profile":"persistent","browserEngine":"chromium","reused":true})
        );
        assert!(observe(&launched, "uiStart", "inert").is_err());
        assert!(observe(&launched, "browserStart", "other").is_err());
        for (key, value) in [
            ("ordinal", json!(1)),
            ("statusCode", json!(65536)),
            ("hasStatus", json!(false)),
            ("sessionId", json!("private fixture")),
            ("url", json!("private fixture")),
        ] {
            let mut rejected = launched.clone();
            rejected[key] = value;
            assert!(observe(&rejected, "browserStart", "inert").is_err());
        }
    }
}
