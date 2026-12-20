//! Only the authenticated service can observe its adapter, approval set and
//! session lock. No device handles, commands or user arguments cross this
//! turn. Rust owns status, Stop, Displays, Batch and the app decision.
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
        if !(scope.action == "status"
            || scope.enabled
                && matches!(scope.action.as_str(), "batch" | "displays" | "stop" | "approve_app" | "revoke_app"))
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
                    match scope.action.as_str() {
                        "stop" => channel.computer_stop(&scope.workspace),
                        "approve_app" => channel.computer_app(&scope.workspace, true),
                        "revoke_app" => channel.computer_app(&scope.workspace, false),
                        "status" => channel.computer_status(&scope.workspace, scope.enabled),
                        "batch" => channel.computer_batch(&scope.workspace),
                        "displays" => channel.computer_displays(&scope.workspace),
                        _ => Err(DENIED),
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

// The child gets only the relation between one held app and an authenticated
// session. The sorted list, label and target binding are confined to the host.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AppReply {
    version: u8,
    request_id: String,
    computer_app: AppFacts,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AppFacts {
    ordinal: u8,
    named: bool,
    member: bool,
    configured: bool,
    count: u32,
    tier: String,
    warning: bool,
}

pub(super) fn app(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    approve: bool,
) -> ActionResult {
    const UNAVAILABLE: &str = "NATIVE_COMPUTER_APP_UNAVAILABLE";
    let frame = json!({"version":VERSION,"requestId":id,"computerAppRequest":{"ordinal":0}});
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
    let reply: AppReply = serde_json::from_slice(&bytes).map_err(|_| UNAVAILABLE)?;
    let facts = reply.computer_app;
    if reply.version != VERSION
        || reply.request_id != id
        || facts.ordinal != 0
        || !matches!(facts.tier.as_str(), "read" | "click" | "full")
        || (facts.member || facts.configured) && (!facts.named || facts.count == 0)
        || !facts.named && (facts.warning || facts.tier != "full")
    {
        return Err(UNAVAILABLE);
    }
    if approve && !facts.named {
        return Ok(json!({"ok":false,"error":"approve_app requires a non-empty app name."}));
    }

    // Configured approvals are the persistent baseline, never a write target.
    // Adding a matching session member still matters if the baseline changes.
    let change = match (approve, facts.member) {
        (true, false) => "add",
        (false, true) => "delete",
        _ => "keep",
    };
    let total = match (facts.configured, change) {
        (false, "add") => facts.count.checked_add(1).ok_or(UNAVAILABLE)?,
        (false, "delete") => facts.count.checked_sub(1).ok_or(UNAVAILABLE)?,
        _ => facts.count,
    };
    let mut result = json!({
        "ok":true, "workspace":alias, "platform":"linux",
        "action": if approve { "approve_app" } else { "revoke_app" },
        "approved":approve, "approvedCount":total, "change":change, "evict":!approve
    });
    if approve {
        result["tier"] = json!(facts.tier);
        result["warningSlot"] = json!(facts.warning);
    }
    Ok(result)
}

#[cfg(test)]
mod app_tests {
    use super::*;
    use std::io::Cursor;

    fn invoke(facts: Value, approve: bool, request_id: &str) -> ActionResult {
        let reply = json!({"version":VERSION,"requestId":request_id,"computerApp":facts});
        let mut frame = Vec::new();
        let result = app(
            &mut Cursor::new(format!("{reply}\n")),
            &mut frame,
            "call",
            "repo",
            approve,
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&frame).unwrap(),
            json!({"version":VERSION,"requestId":"call","computerAppRequest":{"ordinal":0}})
        );
        result
    }

    fn fixture() -> Value {
        json!({"ordinal":0,"named":true,"member":false,"configured":false,
            "count":0,"tier":"full","warning":false})
    }

    #[test]
    fn one_session_membership_change_preserves_config_and_ordered_set_count() {
        for configured in [false, true] {
            for member in [false, true] {
                for approve in [false, true] {
                    let mut facts = fixture();
                    facts["member"] = json!(member);
                    facts["configured"] = json!(configured);
                    facts["count"] = json!(if member || configured { 2 } else { 1 });
                    let body = invoke(facts, approve, "call").unwrap();
                    assert_eq!(body["approved"], approve);
                    assert_eq!(
                        body["approvedCount"],
                        if configured || approve { 2 } else { 1 }
                    );
                    assert_eq!(body["evict"], !approve);
                    assert_eq!(
                        body["change"],
                        if approve == member {
                            "keep"
                        } else if approve {
                            "add"
                        } else {
                            "delete"
                        }
                    );
                    assert_eq!(body.get("tier").is_some(), approve);
                    assert!(body.get("app").is_none() && body.get("approvedApps").is_none());
                }
            }
        }
    }

    #[test]
    fn approve_preserves_policy_tier_and_warning_and_rejects_empty_label() {
        let mut facts = fixture();
        facts["tier"] = json!("click");
        facts["warning"] = json!(true);
        let body = invoke(facts, true, "call").unwrap();
        assert_eq!(body["tier"], "click");
        assert_eq!(body["warningSlot"], true);
        let mut blank = fixture();
        blank["named"] = json!(false);
        assert_eq!(invoke(blank.clone(), true, "call").unwrap()["ok"], false);
        assert_eq!(invoke(blank, false, "call").unwrap()["change"], "keep");
    }

    #[test]
    fn no_unbound_app_mutation_or_extra_authority_is_accepted() {
        assert!(invoke(fixture(), true, "other").is_err());
        for (field, value) in [
            ("app", json!("unexpected")),
            ("session", json!("unexpected")),
            ("ordinal", json!(1)),
            ("tier", json!("other")),
            ("count", json!(u32::MAX)),
            ("member", json!(true)),
            ("configured", json!(true)),
        ] {
            let mut facts = fixture();
            facts[field] = value;
            assert!(invoke(facts, true, "call").is_err());
        }
        for payload in [vec![0; 1025], b"{}".to_vec()] {
            assert!(
                app(
                    &mut Cursor::new(payload),
                    &mut Vec::new(),
                    "call",
                    "repo",
                    true
                )
                .is_err()
            );
        }
    }
}

mod displays_x11;

pub(super) fn displays(alias: &str) -> ActionResult {
    displays_x11::run(alias)
}
