//! Bounded observation of one already attributed Browser page. The host
//! retains its DOM, private page identity, layout/AX provider and UTF-16 text.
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

const DENIED: &str = "NATIVE_BROWSER_SNAPSHOT_UNAVAILABLE";
const INVALID: &str = "INVALID_TOOL_ARGUMENTS";
const MAX_FRAME: u64 = 1024;
const MAX_SNAPSHOT_UNITS: u32 = 64 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Detail {
    Semantic,
    Layout,
}

impl Detail {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Semantic => "semantic",
            Self::Layout => "layout",
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scope {
    action: String,
    workspace: String,
    #[serde(rename = "work_id")]
    work: Option<String>,
    clear_revision: Option<u64>,
    detail: Detail,
    timeout_ms: Value,
}

fn timeout(value: &Value) -> Result<u64, &'static str> {
    match value {
        Value::Null => Ok(10_000),
        value => value
            .as_f64()
            .filter(|n| n.is_finite())
            .map(|n| n.floor().clamp(100.0, 30_000.0) as u64)
            .ok_or(INVALID),
    }
}

impl LiveReadProfile {
    pub fn prepare_installed_browser_snapshot(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        let scope: Scope = serde_json::from_value(Value::Object(args)).map_err(|_| INVALID)?;
        if scope.action != "snapshot"
            || scope.work.as_deref().is_some_and(|id| {
                id.is_empty() || trim(id) != id || id.encode_utf16().count() > 200
            })
            || scope.work.is_some() != scope.clear_revision.is_some()
        {
            return Err(INVALID);
        }
        if !relai_work::read_authority::fingerprint_valid(principal)
            || !aliases.contains(&scope.workspace)
        {
            return Err("AUTHORIZATION_DENIED");
        }
        let timeout = timeout(&scope.timeout_ms)?;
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
                    channel.browser_snapshot(&scope.workspace, scope.detail.as_str(), timeout)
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
    browser_snapshot: Facts,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Facts {
    ordinal: u8,
    units: u32,
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    detail: &str,
    timeout: u64,
) -> ActionResult {
    let max_units = MAX_SNAPSHOT_UNITS + 1;
    let frame = json!({"version":VERSION,"requestId":id,"browserSnapshotRequest":{
        "ordinal":0,"detail":detail,"timeoutMs":timeout,"maxUnits":max_units}});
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
    let facts = received.browser_snapshot;
    if received.version != VERSION
        || received.request_id != id
        || facts.ordinal != 0
        || facts.units > max_units
    {
        return Err(DENIED);
    }
    // Only count UTF-16 units, not Unicode scalar values or UTF-8 bytes.
    let truncated = facts.units > MAX_SNAPSHOT_UNITS;
    Ok(json!({
        "ok":true,"workspace":alias,"action":"snapshot","detail":detail,
        "units":facts.units.min(MAX_SNAPSHOT_UNITS),"truncated":truncated,
        "suffix":if truncated { "\n[truncated]" } else { "" }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn browser_snapshot_orders_one_exact_mode_and_truncates_only_at_the_code_unit_limit() {
        let receive = |reply: Value, newline: bool| {
            let mut write = Vec::new();
            let wire = if newline {
                format!("{reply}\n")
            } else {
                reply.to_string()
            };
            let result = run(
                &mut Cursor::new(wire),
                &mut write,
                "owned",
                "workspace",
                "layout",
                1250,
            );
            assert_eq!(
                serde_json::from_slice::<Value>(&write).unwrap(),
                json!({"version":VERSION,"requestId":"owned","browserSnapshotRequest":{
                    "ordinal":0,"detail":"layout","timeoutMs":1250,"maxUnits":65537}})
            );
            result
        };
        let frame =
            |facts: Value| json!({"version":VERSION,"requestId":"owned","browserSnapshot":facts});
        for (units, truncated) in [(0, false), (65536, false), (65537, true)] {
            let reply = receive(frame(json!({"ordinal":0,"units":units})), true).unwrap();
            assert_eq!(reply["detail"], "layout");
            assert_eq!(reply["units"], units.min(65536));
            assert_eq!(reply["truncated"], truncated);
            assert_eq!(
                reply["suffix"],
                if truncated { "\n[truncated]" } else { "" }
            );
        }
        let mut wrong = frame(json!({"ordinal":0,"units":1}));
        assert_eq!(receive(wrong.clone(), false), Err(DENIED));
        wrong["requestId"] = json!("wrong");
        assert_eq!(receive(wrong, true), Err(DENIED));
        for facts in [
            json!({"ordinal":1,"units":1}),
            json!({"ordinal":0,"units":65538}),
            json!({"ordinal":0,"units":2,"title":"private"}),
            json!({"ordinal":0,"units":2,"snapshot":"x".repeat(1024)}),
        ] {
            assert_eq!(receive(frame(facts), true), Err(DENIED));
        }
        assert_eq!(timeout(&json!(null)), Ok(10_000));
        assert_eq!(timeout(&json!(1250.75)), Ok(1250));
        assert_eq!(timeout(&json!(30_012)), Ok(30_000));
        assert_eq!(timeout(&json!(0)), Ok(100));
    }
}
