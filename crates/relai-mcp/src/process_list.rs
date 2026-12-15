//! Normal installed Process Start, List, Read, Write and Stop over the live manager's observation.
//! No second process registry or Work writer. The host supplies only the
//! synchronous lifecycle facts; this action owns scope, selection and response.
use crate::{
    frames::read_stdio_frame,
    installed_action_protocol::{
        ActionResult, InstalledAction, InstalledPreparedAction, InstalledPreparedScope, VERSION,
        WorkPhase,
    },
    live_read::LiveReadProfile,
};
use relai_process_records::{Phase, StockList, StockOrder, StockSelection};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeSet, HashSet},
    io::BufRead,
    time::{SystemTime, UNIX_EPOCH},
};

mod historical_order;
mod read;
mod start;
mod stop;
mod write;
pub(crate) use stop::stop_delivery;
pub(crate) use write::deliver;
const INVALID: &str = "INVALID_TOOL_ARGUMENTS";
const UNAVAILABLE: &str = "PROCESS_LIST_UNAVAILABLE";
const SCOPE_REQUIRED: &str = "PROCESS_WORKSPACE_CONTEXT_REQUIRED";
const MAX_ROSTER_BYTES: usize = 140 * 1024 * 1024;

fn trim(value: &str) -> &str {
    relai_config_domain::config::trim(value)
}

fn control_process_id(args: &Map<String, Value>) -> Result<&str, &'static str> {
    let process_id = args
        .get("processId")
        .and_then(Value::as_str)
        .filter(|id| (1..=200).contains(&id.encode_utf16().count()))
        .map(trim)
        .ok_or(INVALID)?;
    let suffix = process_id.strip_prefix("proc_").ok_or(INVALID)?;
    if !(20..=160).contains(&suffix.len())
        || !suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(INVALID);
    }
    Ok(process_id)
}

fn phase(value: &str) -> Option<Phase> {
    Some(match value {
        "starting" => Phase::Starting,
        "running" => Phase::Running,
        "stopping" => Phase::Stopping,
        "orphaned" => Phase::Orphaned,
        "stopped" => Phase::Stopped,
        "failed" => Phase::Failed,
        "exited" => Phase::Exited,
        _ => return None,
    })
}

struct ProcessScope {
    workspace: String,
    work_id: String,
    connector: bool,
    principal: String,
    aliases: BTreeSet<String>,
}

impl ProcessScope {
    fn parse(
        args: &Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
        connector: bool,
    ) -> Result<Self, &'static str> {
        let string = |k: &str| {
            args.get(k)
                .map_or(Ok(""), |v| v.as_str().map(trim).ok_or(INVALID))
        };
        let boolean = |k: &str| {
            args.get(k)
                .map_or(Ok(false), |v| v.as_bool().ok_or(INVALID))
        };
        let workspace = string("workspace")?.to_owned();
        let work_id = string("work_id")?.to_owned();
        if boolean("independent")? && !work_id.is_empty() {
            return Err("TASK_SCOPE_CONFLICT");
        }
        if !workspace.is_empty() && !aliases.contains(&workspace) {
            return Err("WORKSPACE_NOT_CONFIGURED");
        }
        if workspace.is_empty() && work_id.is_empty() && connector {
            return Err(SCOPE_REQUIRED);
        }
        if !relai_work::read_authority::fingerprint_valid(principal) {
            return Err("AUTHORIZATION_DENIED");
        }
        Ok(Self {
            workspace,
            work_id,
            connector,
            principal: principal.to_owned(),
            aliases,
        })
    }

    fn authorized_workspace<'a>(&'a self, header: &'a Header) -> Result<&'a str, &'static str> {
        if header.principal != self.principal
            || header.work_id != self.work_id
            || (self.work_id.is_empty() && !header.work_workspace.is_empty())
        {
            return Err("AUTHORIZATION_DENIED");
        }
        let bound = trim(&header.work_workspace);
        if !bound.is_empty() && !self.workspace.is_empty() && bound != self.workspace {
            return Err("PROCESS_WORKSPACE_MISMATCH");
        }
        let workspace = if self.workspace.is_empty() {
            bound
        } else {
            &self.workspace
        };
        if workspace.is_empty() && self.connector {
            return Err(SCOPE_REQUIRED);
        }
        if !workspace.is_empty() && !self.aliases.contains(workspace) {
            return Err("WORKSPACE_NOT_CONFIGURED");
        }
        Ok(workspace)
    }

    fn admit_record(&self, row: &Fact, workspace: &str) -> Result<(), &'static str> {
        if (row.principal_key.is_empty() && self.connector)
            || (!row.principal_key.is_empty() && row.principal_key != self.principal)
        {
            return Err("PROCESS_ACCESS_DENIED");
        }
        if !workspace.is_empty()
            && workspace != trim(&row.workspace_id)
            && workspace != trim(&row.workspace_path)
        {
            return Err("PROCESS_WORKSPACE_MISMATCH");
        }
        Ok(())
    }
}

struct List {
    scope: ProcessScope,
    selection: StockSelection,
}

impl List {
    fn parse(
        args: &Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
        connector: bool,
    ) -> Result<Self, &'static str> {
        if args.get("action").and_then(Value::as_str) != Some("list")
            || args.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "action"
                        | "workspace"
                        | "work_id"
                        | "independent"
                        | "status"
                        | "activeOnly"
                        | "includeTerminal"
                        | "limit"
                )
            })
        {
            return Err(INVALID);
        }
        let scope = ProcessScope::parse(args, principal, aliases, connector)?;
        let boolean = |k: &str| {
            args.get(k)
                .map_or(Ok(false), |v| v.as_bool().ok_or(INVALID))
        };
        let status = args
            .get("status")
            .map(|v| v.as_str().and_then(phase).ok_or(INVALID))
            .transpose()?;
        let limit = args.get("limit").map_or(Ok(100.), |v| {
            v.as_f64()
                .filter(|n| (1.0..=500.0).contains(n))
                .ok_or(INVALID)
        })?;
        // Stock activeOnly:false does not imply includeTerminal; an explicit
        // terminal status is itself sufficient to see that phase.
        boolean("activeOnly")?;
        let selection =
            StockSelection::new(status, false, boolean("includeTerminal")?, false, limit);
        Ok(Self { scope, selection })
    }

    fn call(&self, roster: Roster) -> ActionResult {
        let Roster { header, rows } = roster;
        let workspace = self.scope.authorized_workspace(&header)?;
        let mut rank = StockList::new(self.selection);
        let mut admitted = Vec::new();
        for row in rows {
            if self.scope.admit_record(&row, workspace).is_err() {
                continue;
            }
            let status = phase(&row.status).ok_or(UNAVAILABLE)?;
            if !self.selection.admits(status) {
                continue;
            }
            let index = u32::try_from(admitted.len()).map_err(|_| UNAVAILABLE)?;
            rank.observe(
                index,
                status,
                row.started_ms.map_or(f64::NAN, |ms| ms as f64),
                None,
            );
            admitted.push(row);
        }
        let order = match rank.finish() {
            StockOrder::Ranked(order) => order,
            // A non-transitive historical comparator is never handed to
            // Rust's generic sort; preserve the original stable V8 ordering.
            StockOrder::HostCompatibility => historical_order::ordered(
                &admitted.iter().map(|r| r.started_ms).collect::<Vec<_>>(),
            ),
        };
        let processes = order
            .into_iter()
            .take(self.selection.page_limit())
            .map(|i| admitted[i as usize].public(self.scope.connector))
            .collect::<Vec<_>>();
        header.fresh()?;
        Ok(json!({"ok":true,"count":processes.len(),"processes":processes}))
    }
}

impl LiveReadProfile {
    pub fn prepare_installed_process_list(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
        connector: bool,
    ) -> Result<InstalledAction, &'static str> {
        let list = List::parse(&args, principal, aliases, connector)?;
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope: InstalledPreparedScope {
                workspace_alias: list.scope.workspace.clone(),
                work_id: (!list.scope.work_id.is_empty()).then(|| list.scope.work_id.clone()),
                work_phase: WorkPhase::Host,
                clear_revision: None,
            },
            execute: Box::new(move |_, channel| {
                self.with_verified_state(|_, _, _| {
                    channel.started()?;
                    list.call(channel.process_roster()?)
                })
            }),
        }))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Header {
    version: u8,
    request_id: String,
    principal: String,
    work_id: String,
    work_workspace: String,
    revision: u64,
    count: u32,
    observed_ms: u64,
    expires_ms: u64,
}
impl Header {
    fn fresh(&self) -> Result<(), &'static str> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| UNAVAILABLE)?
            .as_millis();
        if !(self.observed_ms as u128..self.expires_ms as u128).contains(&now)
            || self.expires_ms.saturating_sub(self.observed_ms) > 3000
        {
            return Err(UNAVAILABLE);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Footer {
    version: u8,
    request_id: String,
    principal: String,
    revision: u64,
    count: u32,
    observed_ms: u64,
}

/// Private, single-use observation. No public argument can mint this value.
pub struct Roster {
    header: Header,
    rows: Vec<Fact>,
}

pub(crate) fn read_roster(
    input: &mut impl BufRead,
    request_id: &str,
    single: bool,
    final_frame: bool,
) -> Result<Roster, &'static str> {
    let mut bytes = Vec::new();
    let mut budget = if single {
        3 * 1024 * 1024
    } else {
        MAX_ROSTER_BYTES
    };
    fn frame<T: DeserializeOwned>(
        input: &mut impl BufRead,
        bytes: &mut Vec<u8>,
        budget: &mut usize,
    ) -> Result<T, &'static str> {
        if !read_stdio_frame(input, bytes, true).map_err(|_| UNAVAILABLE)? {
            return Err(UNAVAILABLE);
        }
        *budget = budget.checked_sub(bytes.len()).ok_or(UNAVAILABLE)?;
        serde_json::from_slice(bytes).map_err(|_| UNAVAILABLE)
    }
    let header: Header = frame(input, &mut bytes, &mut budget)?;
    if header.version != VERSION || header.request_id != request_id || (single && header.count != 1)
    {
        return Err(UNAVAILABLE);
    }
    header.fresh()?;
    // Do not allocate from an asserted count or accept an incomplete page.
    let mut rows = vec![];
    let mut ids = HashSet::new();
    for _ in 0..header.count {
        let row: Fact = frame(input, &mut bytes, &mut budget)?;
        if row.process_id.is_empty() || !ids.insert(row.process_id.clone()) {
            return Err(UNAVAILABLE);
        }
        rows.push(row);
    }
    let end: Footer = frame(input, &mut bytes, &mut budget)?;
    if end.version != VERSION
        || end.request_id != request_id
        || end.count != header.count
        || end.principal != header.principal
        || end.revision != header.revision
        || end.observed_ms != header.observed_ms
        || (final_frame && !input.fill_buf().map_err(|_| UNAVAILABLE)?.is_empty())
    {
        return Err(UNAVAILABLE);
    }
    header.fresh()?;
    Ok(Roster { header, rows })
}

// Only display metadata and lifecycle fields from the owner. This closed
// schema intentionally has no command, argv, environment values, log file,
// executable, OS control handle or execution capability.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Fact {
    principal_key: String,
    workspace_id: String,
    workspace_path: String,
    process_id: String,
    work_session_id: String,
    pid: Option<i64>,
    status: String,
    started_at: String,
    started_ms: Option<i64>,
    ended_at: String,
    exit_code: Option<i64>,
    signal: String,
    error: String,
    label: String,
    kind: String,
    purpose: String,
    command_summary: String,
    cwd: String,
    lifecycle: String,
    metadata_revision: String,
    termination_confirmed: Option<bool>,
    root_exit_confirmed: bool,
    termination_error: String,
    windows_controller_unavailable: bool,
    windows_recovery: String,
    recovery_archived_at: String,
    execution_running: bool,
    stdout_bytes: u64,
    stderr_bytes: u64,
    stdout_dropped_bytes: u64,
    stderr_dropped_bytes: u64,
    stdout_start_offset: u64,
    stderr_start_offset: u64,
    environment_keys: Vec<String>,
    pty: bool,
    columns: u32,
    rows: u32,
}

fn some(text: &str) -> Option<&str> {
    (!text.is_empty()).then_some(text)
}

impl Fact {
    fn public(&self, connector: bool) -> Value {
        let recovered = matches!(
            self.signal.as_str(),
            "verified_windows_reboot" | "verified_execution_stopped"
        );
        let mut result = json!({
            "ok":!matches!(self.status.as_str(),"failed"|"orphaned"), "processId":self.process_id,
            "pid":self.pid.filter(|p|*p!=0), "workspace":self.workspace_id,"label":self.label,
            "kind":some(&self.kind).unwrap_or("service"),"purpose":self.purpose,
            "status":self.status,"metadataRevision":self.metadata_revision,
            "lifecycle":some(&self.lifecycle).unwrap_or("persistent"),"terminationConfirmed":self.termination_confirmed,
            "rootExitConfirmed":self.root_exit_confirmed,"workSessionId":some(&self.work_session_id),
            "startedAt":self.started_at, "endedAt":some(&self.ended_at),
            "exitCode":if recovered{None}else{self.exit_code}
        });
        if self.pty {
            result["pty"] = json!(true);
            result["columns"] = json!(self.columns);
            result["rows"] = json!(self.rows);
        }
        if !self.termination_error.is_empty() {
            result["terminationError"] = json!(self.termination_error);
        }
        if !self.error.is_empty() {
            result["error"] = json!(self.error);
        }
        if !connector || self.stdout_bytes > 0 {
            result["stdoutBytes"] = json!(self.stdout_bytes);
        }
        if !connector || self.stderr_bytes > 0 {
            result["stderrBytes"] = json!(self.stderr_bytes);
        }
        if connector {
            if let Some(fields) = result.as_object_mut() {
                fields.retain(|k, v| {
                    !v.is_null() || matches!(k.as_str(), "exitCode" | "terminationConfirmed")
                });
            }
            return result;
        }
        result["workspaceId"] = json!(self.workspace_id);
        result["commandSummary"] = json!(self.command_summary);
        result["cwd"] = json!(self.cwd);
        result["signal"] = json!(some(&self.signal));
        result["environmentKeys"] = json!(self.environment_keys);
        result["stdoutRetainedFromOffset"] = json!(self.stdout_start_offset);
        result["stderrRetainedFromOffset"] = json!(self.stderr_start_offset);
        if self.stdout_dropped_bytes > 0 {
            result["stdoutDroppedBytes"] = json!(self.stdout_dropped_bytes);
        }
        if self.stderr_dropped_bytes > 0 {
            result["stderrDroppedBytes"] = json!(self.stderr_dropped_bytes);
        }
        let unavailable = self.windows_controller_unavailable && self.status == "orphaned";
        result["canArchiveRecovery"] = json!(
            unavailable && self.termination_confirmed != Some(true) && !self.execution_running
        );
        if unavailable {
            result["canStop"] = json!(false);
            result["recovery"] = json!(self.windows_recovery);
        }
        if !self.recovery_archived_at.is_empty() {
            result["recoveryArchivedAt"] = json!(self.recovery_archived_at);
        }
        if recovered {
            result["exitOutcomeKnown"] = json!(false);
            result["durationKnown"] = json!(false);
            result["recovery"] = json!(
                "Cleanup was verified after recovery. The original command exit outcome and running duration were not observed."
            );
        }
        result
    }
}

#[cfg(test)]
mod tests;
