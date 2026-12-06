//! Inert projection of Rel.AI 1.3.0 desktop-host startup routing and recovery.
//! No process, credentials, directory, timer, network callback or app object.
use crate::config::trim;
use serde_json::{Value, json};

const FIXTURE: &str = "relai-synthetic-startup-v1";
fn keys(value: &Value, allowed: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|map| map.keys().all(|key| allowed.contains(&key.as_str())))
}
fn opt_bool(value: &Value, key: &str) -> Result<bool, &'static str> {
    match value.get(key) {
        None => Ok(false),
        Some(value) => value.as_bool().ok_or("invalid_boolean_receipt"),
    }
}
fn checked_version(value: &Value, key: &str) -> Result<(), &'static str> {
    // Validate presence/length without copying an untrusted version into output.
    match value.get(key) {
        None => Ok(()),
        Some(Value::String(s)) if s.len() <= 80 => Ok(()),
        _ => Err("invalid_lifecycle_version"),
    }
}

fn route(input: &Value) -> Result<Value, &'static str> {
    if !keys(input, &["fixture", "action", "configuration", "lifecycle"]) {
        return Err("invalid_startup_route");
    }
    let configured = match input["configuration"].as_str() {
        Some("available") => true,
        Some("missing" | "invalid") => false,
        _ => return Err("invalid_configuration_receipt"),
    };
    let lifecycle = &input["lifecycle"];
    if !keys(
        lifecycle,
        &[
            "updated",
            "openedAtLogin",
            "firstLaunch",
            "previousVersion",
            "currentVersion",
        ],
    ) {
        return Err("invalid_lifecycle_receipt");
    }
    checked_version(lifecycle, "previousVersion")?;
    checked_version(lifecycle, "currentVersion")?;
    let previous = lifecycle["previousVersion"]
        .as_str()
        .map(trim)
        .unwrap_or("");
    let current = lifecycle["currentVersion"].as_str().map(trim).unwrap_or("");
    let returning = opt_bool(lifecycle, "updated")? || !previous.is_empty() && previous != current;
    let first = opt_bool(lifecycle, "firstLaunch")?;
    let login = opt_bool(lifecycle, "openedAtLogin")?;
    let mode = if configured {
        "configured"
    } else if returning {
        "update"
    } else {
        "fresh"
    };
    Ok(json!({"mode":mode,"launchConfigured":configured,
        "background":configured&&login&&!first,"setupWindow":!configured,"updateSetup":mode=="update"}))
}

fn active(activity: Option<&Value>) -> Result<bool, &'static str> {
    let Some(activity) = activity else {
        return Ok(false);
    };
    if !keys(
        activity,
        &["activeTaskCount", "activeCalls", "state", "tasks"],
    ) {
        return Err("invalid_activity_receipt");
    }
    let count = |name: &str| -> Result<u64, &'static str> {
        activity
            .get(name)
            .map(|v| {
                v.as_u64()
                    .filter(|v| *v <= 100_000)
                    .ok_or("invalid_activity_count")
            })
            .unwrap_or(Ok(0))
    };
    let state = match activity.get("state") {
        None => String::new(),
        Some(Value::String(s)) if s.len() <= 32 => s.to_ascii_lowercase(),
        _ => return Err("invalid_activity_state"),
    };
    let busy_from_state = matches!(state.as_str(), "working" | "waiting" | "settling");
    let mut busy_task = false;
    if let Some(tasks) = activity.get("tasks") {
        let tasks = tasks
            .as_array()
            .filter(|v| v.len() <= 64)
            .ok_or("invalid_fixture_task_list")?;
        for task in tasks {
            let status = task
                .as_str()
                .filter(|v| v.len() <= 32)
                .ok_or("invalid_fixture_task")?;
            busy_task |= !matches!(
                status.to_ascii_lowercase().as_str(),
                "completed" | "cancelled" | "failed" | "inactive"
            );
        }
    }
    Ok(count("activeTaskCount")? > 0 || count("activeCalls")? > 0 || busy_task || busy_from_state)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    None,
    Stop,
    Service,
    Dashboard,
}
struct Startup<'a> {
    restart: bool,
    approved: bool,
    busy: bool,
    background: bool,
    first: bool,
    setup_window: bool,
    handoff_timeout: bool,
    listening: bool,
    installer_uncertain: bool,
    pending_logout: bool,
    fault: Fault,
    error: &'a str,
}
impl<'a> Startup<'a> {
    fn parse(raw: &'a Value) -> Result<Self, &'static str> {
        if !keys(
            raw,
            &[
                "fixture",
                "action",
                "restartRequested",
                "restartApproved",
                "activity",
                "background",
                "firstRun",
                "setupWindowPresent",
                "handoffTimeout",
                "resource",
            ],
        ) {
            return Err("invalid_configured_launch");
        }
        let resource = &raw["resource"];
        if !keys(
            resource,
            &[
                "listening",
                "installerUncertain",
                "pendingLogout",
                "fault",
                "errorCode",
            ],
        ) {
            return Err("invalid_startup_resource");
        }
        let fault = match resource.get("fault") {
            None => Fault::None,
            Some(v) if v == "stop" => Fault::Stop,
            Some(v) if v == "service" => Fault::Service,
            Some(v) if v == "dashboard" => Fault::Dashboard,
            _ => return Err("invalid_startup_fault"),
        };
        let error = match resource.get("errorCode") {
            None => "",
            Some(v) => v
                .as_str()
                .filter(|s| {
                    matches!(
                        *s,
                        "" | "configuration_invalid"
                            | "dashboard_unavailable"
                            | "local_service_start_failed"
                            | "local_port_in_use"
                    )
                })
                .ok_or("invalid_startup_error_code")?,
        };
        let startup = Self {
            restart: opt_bool(raw, "restartRequested")?,
            approved: opt_bool(raw, "restartApproved")?,
            busy: active(raw.get("activity"))?,
            background: opt_bool(raw, "background")?,
            first: opt_bool(raw, "firstRun")?,
            setup_window: opt_bool(raw, "setupWindowPresent")?,
            handoff_timeout: opt_bool(raw, "handoffTimeout")?,
            listening: resource["listening"]
                .as_bool()
                .ok_or("missing_resource_readiness")?,
            installer_uncertain: opt_bool(resource, "installerUncertain")?,
            pending_logout: opt_bool(resource, "pendingLogout")?,
            fault,
            error,
        };
        if (fault == Fault::Stop && !startup.restart)
            || (fault == Fault::Dashboard && (!startup.listening || startup.background))
        {
            return Err("inconsistent_startup_resource");
        }
        Ok(startup)
    }
    fn blocker(&self) -> Option<&'static str> {
        if self.error == "configuration_invalid" {
            Some("configuration_invalid")
        } else if self.pending_logout {
            Some("pending_logout")
        } else if self.installer_uncertain {
            Some("unverified_update")
        } else {
            None
        }
    }

    fn project(&self) -> Value {
        let mut steps = Vec::new();
        let mut error = self.error;
        let mut blocker = None;
        let outcome = if self.restart && !self.approved {
            "restart_approval_required"
        } else if self.restart && self.busy {
            "restart_blocked_by_active_work"
        } else {
            steps.push("cancel_retry");
            if !self.background && !self.first && !self.setup_window {
                steps.push("request_startup_splash");
            }
            if self.restart {
                steps.push("request_stop");
            }
            if self.fault != Fault::Stop {
                steps.push("request_start");
                if !self.background {
                    steps.push("wait_local_readiness");
                }
            }
            if !matches!(self.fault, Fault::Stop | Fault::Service)
                && self.listening
                && !self.background
            {
                if self.first {
                    steps.push("request_onboarding_handoff");
                    if self.handoff_timeout {
                        steps.push("handoff_warning");
                    }
                }
                steps.push("request_dashboard");
            }
            if self.fault == Fault::None && self.listening {
                steps.push("startup_stages_completed");
                if self.background {
                    "background_ready"
                } else {
                    "dashboard_ready"
                }
            } else if let Some(reason) = self.blocker() {
                blocker = Some(reason);
                steps.push("request_startup_problem");
                "startup_blocked"
            } else {
                if self.fault != Fault::None && self.error != "dashboard_unavailable" {
                    error = if self.listening {
                        "dashboard_unavailable"
                    } else {
                        "local_service_start_failed"
                    };
                    steps.push("set_startup_error");
                }
                steps.push("request_startup_problem");
                steps.push("request_startup_retry");
                if self.fault != Fault::None && self.listening {
                    "retry_dashboard"
                } else {
                    "retry_local_service"
                }
            }
        };
        json!({"outcome":outcome,"steps":steps,"errorCode":error,"blocker":blocker})
    }
}

pub fn evaluate(input: &Value) -> Result<Value, &'static str> {
    if input["fixture"] != FIXTURE {
        return Err("explicit_fixture_required");
    }
    let state = match input["action"].as_str() {
        Some("route") => route(input)?,
        Some("configured_launch") => Startup::parse(input)?.project(),
        _ => return Err("invalid_fixture_action"),
    };
    Ok(
        json!({"syntheticFixture":true,"evaluationOnly":true,"processesStarted":0,
        "liveConnectionVerified":false,"projection":state}),
    )
}
