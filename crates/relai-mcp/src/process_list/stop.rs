//! Installed Process Stop controls one previously observed manager record.
//! Only the live manager can verify restored OS ownership or drain its
//! existing stop operation. The request may not name a PID, signal or path.
use super::*;
use crate::installed_action_protocol::EffectChannel;
use std::{fs::File, io::Write};

const STALE: &str = "PROCESS_STOP_UNAVAILABLE";

pub(super) struct ProcessStop {
    scope: ProcessScope,
    process_id: String,
    grace_ms: u64,
}

impl ProcessStop {
    pub(super) fn parse(
        args: &Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
        connector: bool,
    ) -> Result<Self, &'static str> {
        if args.get("action").and_then(Value::as_str) != Some("stop")
            || args.keys().any(|key| {
                !matches!(
                    key.as_str(),
                    "action" | "workspace" | "work_id" | "independent" | "processId" | "graceMs"
                )
            })
        {
            return Err(INVALID);
        }
        let grace_ms = args.get("graceMs").map_or(Ok(3000), |v| {
            v.as_f64()
                .filter(|n| (0.0..=30000.0).contains(n))
                .map(|n| n.floor() as u64)
                .ok_or(INVALID)
        })?;
        Ok(Self {
            scope: ProcessScope::parse(args, principal, aliases, connector)?,
            process_id: control_process_id(args)?.to_owned(),
            grace_ms,
        })
    }

    pub(super) fn call(
        self,
        state: &File,
        before: Roster,
        channel: &mut dyn EffectChannel,
    ) -> ActionResult {
        let workspace = self.scope.authorized_workspace(&before.header)?;
        let [row] = before.rows.as_slice() else {
            return Err(STALE);
        };
        if row.process_id != self.process_id || phase(&row.status).is_none() {
            return Err(STALE);
        }
        // As for Read, recovering a persistent process under a different
        // authorized Work is valid. Write's creator-only restriction is not.
        self.scope.admit_record(row, workspace)?;
        let confirmed = |r: &Fact| {
            r.termination_confirmed == Some(true)
                && matches!(r.status.as_str(), "stopped" | "exited" | "failed")
        };
        let duplicate = confirmed(row);
        let unavailable =
            row.windows_controller_unavailable && row.termination_confirmed != Some(true);
        let operation = if unavailable {
            "snapshot"
        } else if duplicate {
            "flush"
        } else {
            "terminate"
        };
        before.header.fresh().map_err(|_| STALE)?;
        let after = channel.process_stop(json!({
            "processId": self.process_id, "revision":before.header.revision,
            "operation":operation, "graceMs":self.grace_ms
        }))?;
        let [record] = after.rows.as_slice() else {
            return Err(STALE);
        };
        let workspace_after = self.scope.authorized_workspace(&after.header)?;
        self.scope.admit_record(record, workspace_after)?;
        if before.header.work_workspace != after.header.work_workspace
            || before.header.revision > after.header.revision
            || record.process_id != row.process_id
            || record.started_at != row.started_at
            || record.pid != row.pid
            || record.principal_key != row.principal_key
            || record.workspace_id != row.workspace_id
            || record.workspace_path != row.workspace_path
            || record.work_session_id != row.work_session_id
            || record.lifecycle != row.lifecycle
            || record.pty != row.pty
        {
            return Err(STALE);
        }
        let unresolved = record.status == "orphaned" && record.termination_confirmed != Some(true);
        if (unavailable && (!record.windows_controller_unavailable || !unresolved))
            || (duplicate && !confirmed(record))
            || (!confirmed(record) && !unresolved)
        {
            return Err(STALE);
        }
        // Stop has the full public metadata contract on both transports.
        // Only the separate dashboard can expose its archival capability.
        let mut result = record.public(false);
        result
            .as_object_mut()
            .ok_or(STALE)?
            .remove("canArchiveRecovery");
        if !unavailable {
            result["duplicate"] = json!(duplicate);
        }
        let read = read::ProcessRead::stop_tails(self.scope, record);
        let mut tails = read.call(state, after).map_err(|_| STALE)?;
        result["stdoutTail"] = tails["stdout"]["text"].take();
        result["stderrTail"] = tails["stderr"]["text"].take();
        Ok(result)
    }
}

impl LiveReadProfile {
    pub fn prepare_installed_process_stop(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
        connector: bool,
    ) -> Result<InstalledAction, &'static str> {
        let stop = ProcessStop::parse(&args, principal, aliases, connector)?;
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope: InstalledPreparedScope {
                workspace_alias: stop.scope.workspace.clone(),
                work_id: (!stop.scope.work_id.is_empty()).then(|| stop.scope.work_id.clone()),
                work_phase: WorkPhase::Host,
                clear_revision: None,
            },
            execute: Box::new(move |_, channel| {
                self.with_verified_state(|state, _, _| {
                    channel.started()?;
                    let roster = channel.process_roster().map_err(|_| STALE)?;
                    stop.call(state, roster, channel)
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
    process_stop_revision: u64,
}

// One admitted command, one matching completion marker, and one fresh
// owner observation held through EOF. No transport or receipt error retries.
pub(crate) fn stop_delivery(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    plan: Value,
) -> Result<Roster, &'static str> {
    let revision = plan["revision"].as_u64().ok_or(STALE)?;
    let packet = json!({"version":VERSION,"requestId":id,"processStop":plan});
    if !crate::frames::write_stdio_reply(output, &packet, true).map_err(|_| STALE)? {
        return Err(STALE);
    }
    let mut bytes = Vec::new();
    if !read_stdio_frame(input, &mut bytes, true).map_err(|_| STALE)? || bytes.len() > 512 {
        return Err(STALE);
    }
    let ack: Ack = serde_json::from_slice(&bytes).map_err(|_| STALE)?;
    if ack.version != VERSION || ack.request_id != id || ack.process_stop_revision != revision {
        return Err(STALE);
    }
    read_roster(input, id, true, true).map_err(|_| STALE)
}
