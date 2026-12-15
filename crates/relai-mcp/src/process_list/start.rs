//! Installed Start owns the decision to reuse one live record or admit one
//! new launch. The resident manager holds the exact invocation reservation,
//! guest handles, rollback and resource limits; none cross this protocol.
use super::*;

const STALE: &str = "PROCESS_START_UNAVAILABLE";

pub(super) struct Start {
    scope: ProcessScope,
    kind: String,
    lifecycle: String,
    pty: bool,
    reuse: bool,
    columns: u64,
    rows: u64,
    startup_wait_ms: u64,
    max_log_bytes: u64,
}

impl Start {
    pub(super) fn parse(
        args: &Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
        connector: bool,
    ) -> Result<Self, &'static str> {
        if args.get("action").and_then(Value::as_str) != Some("start")
            || args.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "action"
                        | "workspace"
                        | "work_id"
                        | "independent"
                        | "kind"
                        | "purposeLength"
                        | "lifecycle"
                        | "pty"
                        | "columns"
                        | "rows"
                        | "startupWaitMs"
                        | "maxLogBytes"
                        | "reuseExisting"
                )
            })
        {
            return Err(INVALID);
        }
        let scope = ProcessScope::parse(args, principal, aliases, connector)?;
        if scope.workspace.is_empty() {
            return Err(SCOPE_REQUIRED);
        }
        let kind = args.get("kind").and_then(Value::as_str).ok_or(INVALID)?;
        if !matches!(kind, "service" | "watcher" | "interactive") {
            return Err("PROCESS_START_KIND_REQUIRED");
        }
        match args
            .get("purposeLength")
            .and_then(Value::as_u64)
            .ok_or(INVALID)?
        {
            0 => return Err("PROCESS_START_PURPOSE_REQUIRED"),
            1..=300 => {}
            _ => return Err("PROCESS_START_PURPOSE_TOO_LONG"),
        }
        let pty = args
            .get("pty")
            .map_or(Ok(false), |v| v.as_bool().ok_or(INVALID))?;
        if pty && kind != "interactive" {
            return Err("PROCESS_START_PTY_REQUIRES_INTERACTIVE");
        }
        if !pty && (args.contains_key("columns") || args.contains_key("rows")) {
            return Err("PROCESS_START_SIZE_REQUIRES_PTY");
        }
        let lifecycle = args
            .get("lifecycle")
            .map_or(Ok("persistent"), |v| v.as_str().ok_or(INVALID))?;
        if !matches!(lifecycle, "persistent" | "task") {
            return Err("PROCESS_START_INVALID_LIFECYCLE");
        }
        if lifecycle == "task" && scope.work_id.is_empty() {
            return Err("PROCESS_TASK_LIFETIME_REQUIRES_WORK_ID");
        }
        let bounded = |k: &str, default: u64, min: u64, max: u64| {
            args.get(k).map_or(Ok(default), |v| {
                v.as_f64()
                    .filter(|n| n.is_finite())
                    .map(|n| (n.floor() as u64).clamp(min, max))
                    .ok_or(INVALID)
            })
        };
        Ok(Self {
            scope,
            kind: kind.into(),
            lifecycle: lifecycle.into(),
            pty,
            reuse: args
                .get("reuseExisting")
                .map_or(Ok(true), |v| v.as_bool().ok_or(INVALID))?,
            columns: bounded("columns", 80, 1, 1000)?,
            rows: bounded("rows", 24, 1, 1000)?,
            startup_wait_ms: bounded("startupWaitMs", 750, 0, 30000)?,
            max_log_bytes: bounded("maxLogBytes", 16 * 1024 * 1024, 65536, 256 * 1024 * 1024)?,
        })
    }

    pub(super) fn call(self, roster: Roster) -> ActionResult {
        let workspace = self.scope.authorized_workspace(&roster.header)?;
        if self.lifecycle == "task" && trim(&roster.header.work_workspace) != workspace {
            return Err("PROCESS_TASK_WORKSPACE_REQUIRED");
        }
        let mut selected = None;
        // The host supplies the exact-fingerprint bucket in manager order,
        // not a chosen record. Terminal history cannot be adopted.
        if self.reuse {
            for row in &roster.rows {
                self.scope.admit_record(row, workspace)?;
                if row.principal_key != self.scope.principal
                    || row.workspace_id != workspace
                    || row.work_session_id != self.scope.work_id
                    || row.lifecycle != self.lifecycle
                    || row.kind != self.kind
                    || row.pty != self.pty
                {
                    return Err(STALE);
                }
                if selected.is_none() && matches!(row.status.as_str(), "starting" | "running") {
                    selected = Some(row.process_id.as_str());
                }
            }
        } else if !roster.rows.is_empty() {
            return Err(STALE);
        }
        roster.header.fresh().map_err(|_| STALE)?;
        Ok(
            json!({"ok":true,"operation":if selected.is_some(){"reuse"}else{"launch"},
            "processId":selected, "workspace":workspace,"work_id":self.scope.work_id,
            "revision":roster.header.revision,"kind":self.kind,"lifecycle":self.lifecycle,"pty":self.pty,
            "columns":self.columns,"rows":self.rows,"startupWaitMs":self.startup_wait_ms,"maxLogBytes":self.max_log_bytes}),
        )
    }
}

impl LiveReadProfile {
    pub fn prepare_installed_process_start(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
        connector: bool,
    ) -> Result<InstalledAction, &'static str> {
        let start = Start::parse(&args, principal, aliases, connector)?;
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope: InstalledPreparedScope {
                workspace_alias: start.scope.workspace.clone(),
                work_id: (!start.scope.work_id.is_empty()).then(|| start.scope.work_id.clone()),
                work_phase: WorkPhase::Host,
                clear_revision: None,
            },
            execute: Box::new(move |_, channel| {
                self.with_verified_state(|_, _, _| {
                    channel.started()?;
                    start.call(channel.process_roster().map_err(|_| STALE)?)
                })
            }),
        }))
    }
}
