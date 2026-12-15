//! Only the authenticated service can observe its adapter, approval set and
//! session lock. No device handles, commands or user arguments cross this
//! turn. Rust owns status projection and the logical Stop decision.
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

const DENIED: &str = "NATIVE_COMPUTER_STATUS_UNAVAILABLE";
const FRAME_MAX: u64 = 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scope {
    action: String,
    workspace: String,
    #[serde(rename = "work_id")]
    work: Option<String>,
    clear_revision: Option<u64>,
    enabled: bool,
}

impl LiveReadProfile {
    pub fn prepare_installed_computer_status(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        let scope: Scope =
            serde_json::from_value(Value::Object(args)).map_err(|_| "INVALID_TOOL_ARGUMENTS")?;
        if !(scope.action == "status" || (scope.action == "stop" && scope.enabled))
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
                work_id: scope.work.clone(),
                work_phase: WorkPhase::Host,
                clear_revision: scope.clear_revision,
            },
            execute: Box::new(move |_, channel| {
                self.with_verified_state(|_, _, config| {
                    // A status query needs no workspace files. Its outer authenticated
                    // queue turn is the sole Work writer, just as for other host facts.
                    if !config["workspaces"]
                        .get(&scope.workspace)
                        .is_some_and(Value::is_object)
                        || config["computerControl"]["enabled"].as_bool() != Some(scope.enabled)
                    {
                        return Err(DENIED);
                    }
                    channel.started()?;
                    if scope.action == "stop" {
                        channel.computer_stop(&scope.workspace)
                    } else {
                        channel.computer_status(&scope.workspace, scope.enabled)
                    }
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
    computer_status: Facts,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Facts {
    ordinal: u8,
    engine: Option<String>,
    approved_count: u64,
    lock: Option<Lock>,
    environment: Environment,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lock {
    holder: String,
    since: String,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Environment {
    Reported {
        available: bool,
        platform: Option<String>,
        displays: Option<u64>,
        error: Option<String>,
    },
    Failed {
        reason: String,
    },
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    enabled: bool,
) -> ActionResult {
    let frame = json!({"version":VERSION,"requestId":id,"computerStatusRequest":{"ordinal":0}});
    if !write_stdio_reply(output, &frame, true).map_err(|_| DENIED)? {
        return Err(DENIED);
    }
    let mut bytes = Vec::new();
    let n = input
        .by_ref()
        .take(FRAME_MAX + 1)
        .read_until(b'\n', &mut bytes)
        .map_err(|_| DENIED)?;
    if n as u64 > FRAME_MAX || !bytes.ends_with(b"\n") {
        return Err(DENIED);
    }
    let reply: Host = serde_json::from_slice(&bytes).map_err(|_| DENIED)?;
    if reply.version != VERSION || reply.request_id != id || reply.computer_status.ordinal != 0 {
        return Err(DENIED);
    }
    let facts = reply.computer_status;
    // The original sorted/deduplicated session list stays in one host slot,
    // including arbitrary JS labels. Only that slot can be expanded by the host.
    let mut body = json!({
        "ok":true, "action":"status", "workspace":alias, "enabled":enabled,
        "engine": facts.engine.as_deref().filter(|s| !s.is_empty()).unwrap_or("@midscene/computer"),
        "approvedApps": facts.approved_count, "controlling": facts.lock.is_some(),
    });
    let (available, platform, error) = match facts.environment {
        Environment::Reported {
            available,
            platform,
            displays,
            error,
        } => {
            body["displays"] = json!(displays.unwrap_or(0));
            (available, platform, error.filter(|e| !e.is_empty()))
        }
        // A thrown adapter did not report the display count, not even zero.
        Environment::Failed { reason } => (false, None, Some(reason)),
    };
    body["available"] = json!(available);
    body["platform"] = json!(
        platform
            .as_deref()
            .filter(|p| !p.is_empty())
            .unwrap_or(std::env::consts::OS)
    );
    if let Some(lock) = facts.lock {
        body["banner"] = json!(format!(
            "Computer control active for '{}'. Send relai_computer stop or abort (Esc) to release.",
            lock.holder
        ));
        body["lockedBy"] = json!(lock.holder);
        body["lockSince"] = json!(lock.since);
    }
    if let Some(error) = error {
        body["message"] = json!(format!("Computer control runtime is unavailable: {error}"));
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn invoke(facts: Value) -> ActionResult {
        let mut reply = serde_json::to_vec(&json!({
            "version":VERSION,"requestId":"inert","computerStatus":facts
        }))
        .unwrap();
        reply.push(b'\n');
        let mut output = Vec::new();
        let body = run(&mut Cursor::new(reply), &mut output, "inert", "alpha", true);
        assert_eq!(
            serde_json::from_slice::<Value>(&output).unwrap(),
            json!({"version":VERSION,"requestId":"inert","computerStatusRequest":{"ordinal":0}})
        );
        body
    }

    #[test]
    fn status_uses_only_the_live_metadata_turn() {
        let mut facts = json!({
            "ordinal":0,"engine":"inert","approvedCount":2,
            "lock":{"holder":"task:0123456789abcdef","since":"2026-01-01T00:00:00.000Z"},
            "environment":{"kind":"reported","available":true,"platform":"fixture","displays":3}
        });
        assert_eq!(
            invoke(facts.clone()).unwrap(),
            json!({
                "ok":true,"action":"status","workspace":"alpha","enabled":true,
                "available":true,"platform":"fixture","engine":"inert","displays":3,"approvedApps":2,
                "controlling":true,"lockedBy":"task:0123456789abcdef","lockSince":"2026-01-01T00:00:00.000Z",
                "banner":"Computer control active for 'task:0123456789abcdef'. Send relai_computer stop or abort (Esc) to release."
            })
        );
        facts["ordinal"] = json!(1);
        assert_eq!(invoke(facts.clone()).unwrap_err(), DENIED);
        facts["ordinal"] = json!(0);
        facts["environment"]["command"] = json!("not-an-observation");
        assert_eq!(invoke(facts).unwrap_err(), DENIED);
    }

    #[test]
    fn absent_display_count_differs_from_a_thrown_observation() {
        let mut facts = json!({"ordinal":0,"approvedCount":0,
            "environment":{"kind":"reported","available":false,"error":"no display"}});
        let reported = invoke(facts.clone()).unwrap();
        assert_eq!(reported["displays"], 0);
        assert_eq!(reported["platform"], "linux");
        assert_eq!(reported["engine"], "@midscene/computer");
        assert_eq!(
            reported["message"],
            "Computer control runtime is unavailable: no display"
        );
        assert_eq!(reported["controlling"], false);
        assert!(reported.get("banner").is_none());
        facts["environment"] = json!({"kind":"failed","reason":"not installed"});
        let failed = invoke(facts).unwrap();
        assert_eq!(failed["available"], false);
        assert!(failed.get("displays").is_none());
        assert_eq!(
            failed["message"],
            "Computer control runtime is unavailable: not installed"
        );
    }
}

// The installed host retains the opaque session key, lock identity and
// AbortController. Only this one-shot relation crosses the private channel.
// A plan authorizes a single compare-and-retire in the same queued turn.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StopReply {
    version: u8,
    request_id: String,
    computer_stop: StopFacts,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StopFacts {
    ordinal: u8,
    lock: LockRelation,
    active: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum LockRelation {
    Absent,
    Owned,
    Foreign,
}

pub(super) fn stop(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
) -> ActionResult {
    const UNAVAILABLE: &str = "NATIVE_COMPUTER_STOP_UNAVAILABLE";
    let frame = json!({"version":VERSION,"requestId":id,"computerStopRequest":{"ordinal":0}});
    if !write_stdio_reply(output, &frame, true).map_err(|_| UNAVAILABLE)? {
        return Err(UNAVAILABLE);
    }
    let mut bytes = Vec::new();
    let count = input
        .by_ref()
        .take(1025)
        .read_until(b'\n', &mut bytes)
        .map_err(|_| UNAVAILABLE)?;
    if count > 1024 || !bytes.ends_with(b"\n") {
        return Err(UNAVAILABLE);
    }
    let reply: StopReply = serde_json::from_slice(&bytes).map_err(|_| UNAVAILABLE)?;
    if reply.version != VERSION || reply.request_id != id || reply.computer_stop.ordinal != 0 {
        return Err(UNAVAILABLE);
    }
    let facts = reply.computer_stop;
    let released = match facts.lock {
        LockRelation::Foreign => {
            return Ok(json!({"ok":false,"errorCode":"COMPUTER_SESSION_LOCKED"}));
        }
        LockRelation::Owned => true,
        LockRelation::Absent => false,
    };
    let mut body = json!({"ok":true,"action":"stop","workspace":alias,"platform":"linux","executed":true,
        "released":released,"controlling":false,"cancel":facts.active,"clear":true});
    if facts.active {
        body["message"] = json!(
            "Older queued actions were stopped. Input already sent to an app may still finish; check its state before retrying."
        );
    }
    Ok(body)
}

#[cfg(test)]
mod stop_tests {
    use super::*;
    fn decide(facts: Value, id: &str) -> ActionResult {
        let reply = json!({"version":VERSION,"requestId":id,"computerStop":facts});
        let mut frame = Vec::new();
        let decision = stop(
            &mut std::io::Cursor::new(format!("{reply}\n")),
            &mut frame,
            "test",
            "repo",
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&frame).unwrap(),
            json!({"version":VERSION,"requestId":"test","computerStopRequest":{"ordinal":0}})
        );
        decision
    }
    #[test]
    fn stop_is_session_scoped_and_never_controls_a_foreign_owner() {
        for active in [false, true] {
            let decide = |lock: &str| {
                decide(json!({"ordinal":0,"lock":lock,"active":active}), "test").unwrap()
            };
            let denied = decide("foreign");
            assert_eq!(
                denied,
                json!({"ok":false,"errorCode":"COMPUTER_SESSION_LOCKED"})
            );
            for (lock, released) in [("absent", false), ("owned", true)] {
                let result = decide(lock);
                assert_eq!(result["released"], released);
                assert_eq!(result["cancel"], active);
                assert_eq!(result["clear"], true);
                assert_eq!(result["controlling"], false);
                assert_eq!(result.get("message").is_some(), active);
                assert_eq!(result["action"], "stop");
            }
        }
    }
    #[test]
    fn stop_accepts_only_the_same_private_observation() {
        let facts = json!({"ordinal":0,"lock":"absent","active":false});
        assert!(decide(facts.clone(), "stale").is_err());
        for (k, v) in [
            ("ordinal", json!(1)),
            ("lock", json!("other")),
            ("active", json!(1)),
            ("sessionId", json!("session")),
            ("app", json!("unused")),
            ("release", json!(true)),
        ] {
            let mut changed = facts.clone();
            changed[k] = v;
            assert!(decide(changed, "test").is_err(), "{k}");
        }
    }
}
