//! Inert projection of a narrow 1.3.0 desktop lifecycle receipt sequence.
//! No timer, subprocess, socket, tunnel, authorization or filesystem calls.
use serde_json::{Value, json};

const FIXTURE: &str = "relai-synthetic-desktop-runtime-v1";
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Stopped,
    LocalPending,
    TunnelPending,
    Attached,
    RestartDrain,
    StopDrain,
    Failed,
}

struct Replay {
    phase: Phase,
    generation: u64,
    local: bool,
    starting: bool,
    tunnel: &'static str,
    error: &'static str,
    cleanup: Value,
}
impl Default for Replay {
    fn default() -> Self {
        Self {
            phase: Phase::Stopped,
            generation: 0,
            local: false,
            starting: false,
            tunnel: "stopped",
            error: "",
            cleanup: Value::Null,
        }
    }
}
fn allowed(o: &Value, keys: &[&str]) -> bool {
    o.as_object()
        .is_some_and(|m| m.keys().all(|k| keys.contains(&k.as_str())))
}
fn required_bool(object: &Value, key: &str) -> Result<bool, &'static str> {
    object[key]
        .as_bool()
        .ok_or("missing_typed_cleanup_evidence")
}
fn required_count(object: &Value, key: &str) -> Result<u64, &'static str> {
    object[key]
        .as_u64()
        .filter(|v| *v <= 100_000)
        .ok_or("missing_typed_cleanup_evidence")
}

impl Replay {
    fn apply(&mut self, message: &Value) -> Result<&'static str, &'static str> {
        let event = message["event"].as_str().ok_or("invalid_fixture_event")?;
        let fields: &[&str] = match event {
            "start" | "restart" | "stop" => &["event"],
            "restart_drained" => &["event", "generation"],
            "local_receipt" | "tunnel_receipt" => &["event", "generation", "outcome", "errorCode"],
            "shutdown_receipt" => &["event", "generation", "cleanup"],
            _ => return Err("invalid_fixture_event"),
        };
        if !allowed(message, fields) {
            return Err("invalid_fixture_event");
        }
        if fields.contains(&"generation") {
            let generation = message["generation"]
                .as_u64()
                .filter(|v| *v > 0)
                .ok_or("invalid_fixture_generation")?;
            if generation < self.generation {
                return Ok("stale_receipt_ignored");
            }
            if generation > self.generation {
                return Err("future_fixture_generation");
            }
        }
        match event {
            "start" if matches!(self.phase, Phase::Stopped | Phase::Failed) => {
                self.generation += 1;
                self.phase = Phase::LocalPending;
                self.local = false;
                self.starting = true;
                self.tunnel = "starting";
                self.error = "";
                self.cleanup = Value::Null;
            }
            "local_receipt" if self.phase == Phase::LocalPending => {
                match message["outcome"].as_str() {
                    Some("ready") if message["errorCode"].is_null() => {
                        self.phase = Phase::TunnelPending;
                        self.local = true;
                        self.starting = false;
                    }
                    Some("terminal_failure") => {
                        self.phase = Phase::Failed;
                        self.starting = false;
                        self.tunnel = "failed";
                        self.error = match message["errorCode"].as_str() {
                            Some("local_port_in_use") => "local_port_in_use",
                            Some("local_service_start_failed") => "local_service_start_failed",
                            _ => return Err("invalid_fixture_local_failure"),
                        };
                    }
                    _ => return Err("invalid_fixture_outcome"),
                }
            }
            "tunnel_receipt" if self.phase == Phase::TunnelPending => {
                self.phase = Phase::Attached;
                match message["outcome"].as_str() {
                    Some("running") if message["errorCode"].is_null() => {
                        self.tunnel = "running";
                        self.error = "";
                    }
                    Some("degraded") if message["errorCode"].is_null() => {
                        self.tunnel = "degraded";
                        self.error = "tunnel_connection_interrupted";
                    }
                    Some("failed") => {
                        (self.tunnel, self.error) = match message["errorCode"].as_str() {
                            Some("tunnel_credentials_unavailable") => {
                                ("failed", "tunnel_credentials_unavailable")
                            }
                            Some("tunnel_authentication_failed") => {
                                ("failed", "tunnel_authentication_failed")
                            }
                            Some("tunnel_access_denied") => ("failed", "tunnel_access_denied"),
                            Some("tunnel_not_found") => ("failed", "tunnel_not_found"),
                            Some("tunnel_runtime_unavailable") => {
                                ("failed", "tunnel_runtime_unavailable")
                            }
                            Some("tunnel_connection_interrupted" | "other_failure") => {
                                ("degraded", "tunnel_connection_interrupted")
                            }
                            _ => return Err("invalid_fixture_tunnel_failure"),
                        }
                    }
                    _ => return Err("invalid_fixture_outcome"),
                }
            }
            "restart" if self.phase == Phase::Attached => {
                // The release changes dashboard authorization generation before
                // waiting for the previous tunnel to drain, not after.
                self.generation += 1;
                self.phase = Phase::RestartDrain;
            }
            "restart_drained" if self.phase == Phase::RestartDrain => {
                self.phase = Phase::TunnelPending;
                self.tunnel = "starting";
                self.error = "";
            }
            "stop" if self.phase == Phase::StopDrain => return Ok("stop_already_pending"),
            "stop" => {
                self.generation += 1;
                self.phase = Phase::StopDrain;
                self.cleanup = Value::Null;
            }
            "shutdown_receipt" if self.phase == Phase::StopDrain => {
                let cleanup = &message["cleanup"];
                if !allowed(
                    cleanup,
                    &[
                        "localReportedClean",
                        "localClosed",
                        "localForced",
                        "primaryStopped",
                        "primaryExited",
                        "additionalStopped",
                        "managedAttempted",
                        "managedStopped",
                        "managedOrphaned",
                    ],
                ) {
                    return Err("invalid_fixture_cleanup");
                }
                let local = required_bool(cleanup, "localReportedClean")?;
                let closed = required_bool(cleanup, "localClosed")?;
                let forced = required_bool(cleanup, "localForced")?;
                let primary_stopped = required_bool(cleanup, "primaryStopped")?;
                let primary_exited = required_bool(cleanup, "primaryExited")?;
                let additional = required_bool(cleanup, "additionalStopped")?;
                let attempted = required_count(cleanup, "managedAttempted")?;
                let stopped = required_count(cleanup, "managedStopped")?;
                let orphaned = required_count(cleanup, "managedOrphaned")?;
                if stopped > attempted {
                    return Err("invalid_fixture_cleanup_counts");
                }
                // Rel.AI's stop projection reports its UI stopped even when
                // runtime evidence is dirty. Never make that a reaped receipt.
                let release_clean = local && primary_stopped && primary_exited && additional;
                self.cleanup = json!({"releaseCleanupClean":release_clean,
                    "fixtureStopEvidenceComplete":release_clean&&closed&&orphaned==0&&stopped==attempted,
                    "localClosed":closed,"localForced":forced,"primaryStopped":primary_stopped,
                    "primaryExited":primary_exited,"additionalStopped":additional,
                    "managedAttempted":attempted,"managedStopped":stopped,"managedOrphaned":orphaned});
                self.phase = Phase::Stopped;
                self.local = false;
                self.starting = false;
                self.tunnel = "stopped";
                self.error = "";
            }
            _ => return Err("unsupported_fixture_transition"),
        }
        Ok("applied")
    }

    fn snapshot(&self, disposition: &str) -> Value {
        let authorized_generation =
            (self.local && self.phase != Phase::StopDrain).then_some(self.generation);
        json!({
            "generation":self.generation,"disposition":disposition,
            "serverRunning":self.local,"starting":self.starting,"tunnelStatus":self.tunnel,
            "errorCode":self.error,"dashboardIdentityGeneration":authorized_generation,
            "cleanup":self.cleanup
        })
    }
}

pub fn replay(input: &Value) -> Result<Value, &'static str> {
    if !allowed(input, &["fixture", "events"]) || input["fixture"] != FIXTURE {
        return Err("synthetic_runtime_fixture_required");
    }
    let events = input["events"]
        .as_array()
        .filter(|v| !v.is_empty() && v.len() <= 64)
        .ok_or("invalid_fixture_trace")?;
    let mut model = Replay::default();
    let mut trace = Vec::with_capacity(events.len());
    for message in events {
        let state = model.apply(message)?;
        trace.push(model.snapshot(state));
    }
    Ok(
        json!({"syntheticFixture":true,"evaluationOnly":true,"liveConnectionVerified":false,
        "processesStarted":0,"trace":trace}),
    )
}
