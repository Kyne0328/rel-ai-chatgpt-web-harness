//! Only two task-wide actions cross this bridge. A replayed confirmation,
//! changed task or stale page must not be retargeted to a different task.
use super::{TaskCursor, project};
use crate::{
    desktop_service::{
        ServiceSupervisor,
        dashboard::{Checked, Dashboard, DashboardSave, Route},
    },
    installed_action_protocol::uuid,
};
use DashboardSave::{Conflict, Invalid, Unconfirmed};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Action {
    Stop,
    Cancel,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TaskControl {
    action: Action,
    id: String,
    started_at: String,
    cursor: Option<TaskCursor>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TaskControlResult {
    Declined,
    Busy,
    Unavailable,
    Conflict,
    Unconfirmed,
    StopRequested { count: usize },
    NoRunningActions,
    Cancelling { cleanup_confirmed: bool },
    Cancelled { cleanup_confirmed: bool },
}

impl From<DashboardSave> for TaskControlResult {
    fn from(value: DashboardSave) -> Self {
        match value {
            DashboardSave::Busy => Self::Busy,
            DashboardSave::Conflict | DashboardSave::Invalid => Self::Conflict,
            DashboardSave::Unavailable => Self::Unavailable,
            _ => Self::Unconfirmed,
        }
    }
}

#[derive(PartialEq, Eq)]
struct Target {
    workspace: String,
    status: String,
    operations: BTreeSet<String>,
}

/// Non-serializable, single-use confirmation state. Neither the cookie nor
/// operation identifiers leave Rust. There is no caller-specified reason,
/// trusted flag, target operation, URL or authority.
pub struct PreparedTaskControl {
    session: Dashboard,
    request: TaskControl,
    target: Target,
}

impl PreparedTaskControl {
    pub fn prompt(&self) -> (&'static str, String, &'static str) {
        // Only the UUID matched against live history enters the OS prompt.
        let id = &self.request.id;
        match self.request.action {
            Action::Stop => (
                "Stop running actions?",
                format!(
                    "Stop all current actions for task {id}?\nThe task stays open. Long-running managed commands can continue."
                ),
                "Stop actions",
            ),
            Action::Cancel => (
                "Cancel task?",
                format!(
                    "Cancel task {id} and stop its current actions?\nThis cannot be undone. Long-running managed commands can continue."
                ),
                "Cancel task",
            ),
        }
    }
}

impl TaskControl {
    fn validate(&self) -> Checked<()> {
        if !uuid(&self.id)
            || self.started_at.is_empty()
            || self.started_at.len() > 64
            || !self.started_at.bytes().all(|b| b.is_ascii_graphic())
            || self.cursor.as_ref().is_some_and(|cursor| !cursor.valid())
        {
            return Err(Invalid);
        }
        Ok(())
    }

    fn target(&self, body: &Value) -> Checked<Target> {
        let page = project(body, self.cursor.as_ref())?;
        let (index, task) = page
            .tasks
            .into_iter()
            .enumerate()
            .find(|(_, t)| self.id == t.id)
            .ok_or(Conflict)?;
        let row = &body["tasks"][index];
        if !matches!(
            task.status.as_str(),
            "queued" | "planning" | "running" | "validating"
        ) || row["status"].as_str() != Some(task.status.as_str())
            || task.started_at != self.started_at
            || !row["cancellationRequestedAt"].is_null()
            || !row["endedAt"].is_null()
        {
            return Err(Conflict);
        }
        let mut operations = BTreeSet::new();
        if self.action == Action::Stop {
            let entries = row["currentOperations"]
                .as_array()
                .filter(|ops| !ops.is_empty())
                .ok_or(Conflict)?;
            for op in entries {
                let id = op["id"]
                    .as_str()
                    .or_else(|| op["operationId"].as_str())
                    .or_else(|| op["invocationId"].as_str())
                    .filter(|id| super::valid_id(id))
                    .ok_or(Conflict)?;
                if !operations.insert(id.to_owned()) {
                    return Err(Conflict);
                }
            }
        }
        Ok(Target {
            workspace: task.workspace,
            status: task.status,
            operations,
        })
    }

    fn observe(&self, session: &Dashboard, service: &mut ServiceSupervisor) -> Checked<Target> {
        let (_, body) = session
            .owner
            .exchange(service, Route::Tasks(&session.cookie, self.cursor.as_ref()))?;
        self.target(&body)
    }

    fn result(&self, data: &Value) -> Checked<TaskControlResult> {
        if data["ok"] != true || data["work_id"] != self.id {
            return Err(Unconfirmed);
        }
        match self.action {
            Action::Stop => {
                let stopped = data["stoppedOperationIds"].as_array().ok_or(Unconfirmed)?;
                let count = stopped.len();
                if data["stoppedOperationCount"].as_u64() != Some(count as u64)
                    || data["duplicate"].as_bool() != Some(count == 0)
                    || !stopped
                        .iter()
                        .all(|id| id.as_str().is_some_and(super::valid_id))
                    || stopped
                        .iter()
                        .map(Value::as_str)
                        .collect::<BTreeSet<_>>()
                        .len()
                        != count
                {
                    return Err(Unconfirmed);
                }
                Ok(if count == 0 {
                    TaskControlResult::NoRunningActions
                } else {
                    TaskControlResult::StopRequested { count }
                })
            }
            Action::Cancel => {
                let cleanup_confirmed = data["processCleanup"]["complete"] == true;
                match data["status"].as_str() {
                    Some("cancelling") => Ok(TaskControlResult::Cancelling { cleanup_confirmed }),
                    Some("cancelled") => Ok(TaskControlResult::Cancelled { cleanup_confirmed }),
                    _ => Err(Unconfirmed),
                }
            }
        }
    }
}

impl ServiceSupervisor {
    pub fn prepare_task_control(
        &mut self,
        state: &Path,
        request: TaskControl,
    ) -> Checked<PreparedTaskControl> {
        request.validate()?;
        let session = Dashboard::login(self, state)?;
        let target = request.observe(&session, self)?;
        Ok(PreparedTaskControl {
            session,
            request,
            target,
        })
    }

    pub fn submit_task_control(
        &mut self,
        state: &Path,
        prepared: PreparedTaskControl,
    ) -> Checked<TaskControlResult> {
        let PreparedTaskControl {
            session,
            request,
            target,
        } = prepared;
        session.reauthorize(self, state)?;
        if request.observe(&session, self)? != target {
            return Err(Conflict);
        }
        // This is the stock authenticated Dashboard handler. It performs
        // final live Work checks and owns cancellation/drain. Never retry.
        let payload = json!({"action":request.action, "work_id":request.id});
        let (_, response) = session
            .owner
            .exchange(self, Route::Control(&session.cookie, &payload))?;
        request.result(&response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: &str = "74f99a09-e568-4bf6-b6a9-a7cea282d1f5";

    fn request(action: &str) -> Value {
        json!({"id":ID,"action":action,"cursor":null,"startedAt":"2026-12-01T12:30:00Z"})
    }

    #[test]
    fn task_control_is_typed_and_cannot_carry_an_authorization_or_operation() {
        for extra in [
            "trustedLocalTaskControl",
            "credential",
            "work_id",
            "operationId",
            "reason",
            "confirmed",
            "url",
        ] {
            let mut invalid = request("cancel");
            invalid[extra] = json!(true);
            assert!(serde_json::from_value::<TaskControl>(invalid).is_err());
        }
        for action in ["", "goal_stop", "begin", "unknown", "stop "] {
            assert!(serde_json::from_value::<TaskControl>(request(action)).is_err());
        }
        for invalid in [
            "",
            "work-untrusted",
            "74f99a09-e568-4bf6-b6a9-a7cea282d1f5\n",
            &ID.to_uppercase(),
        ] {
            let mut r = request("cancel");
            r["id"] = json!(invalid);
            assert_eq!(
                serde_json::from_value::<TaskControl>(r).unwrap().validate(),
                Err(Invalid)
            );
        }
        let payload = json!({"action":"stop","work_id":ID});
        let post = Route::Control("demo", &payload).encode(3456).unwrap();
        assert!(post.starts_with("POST /api/tasks/control HTTP/1.1\r\n"));
        assert!(post.contains("Origin: http://127.0.0.1:3456\r\n"));
        assert!(post.ends_with(&payload.to_string()));
    }

    #[test]
    fn control_needs_the_live_task_and_checks_the_exact_response() {
        let cancel: TaskControl = serde_json::from_value(request("cancel")).unwrap();
        let stop: TaskControl = serde_json::from_value(request("stop")).unwrap();
        let mut body = json!({"tasks":[{"id":ID, "startedAt":"2026-12-01T12:30:00Z", "status":"running",
           "currentOperations":[{"id":"first"}]}], "page":{"hasMore":false}});
        let before = stop.target(&body).unwrap();
        body["tasks"][0]["currentOperations"][0]["id"] = json!("replacement");
        assert!(before != stop.target(&body).unwrap());
        body["tasks"][0]["currentOperations"] = json!([]);
        assert!(matches!(stop.target(&body), Err(Conflict)));
        assert!(cancel.target(&body).is_ok());
        for (name, bad) in [
            ("status", "cancelled"),
            ("status", "inactive"),
            ("id", "other"),
            ("startedAt", "2026-12-01T12:30:01Z"),
            ("cancellationRequestedAt", "pending"),
        ] {
            let mut stale = body.clone();
            stale["tasks"][0][name] = json!(bad);
            assert!(matches!(cancel.target(&stale), Err(Conflict)));
        }
        let result = json!({"ok":true,"work_id":ID,"status":"cancelling","processCleanup":{"complete":false}});
        assert_eq!(
            cancel.result(&result),
            Ok(TaskControlResult::Cancelling {
                cleanup_confirmed: false
            })
        );
        assert_eq!(
            cancel.result(&json!({"ok":true,"work_id":"other","status":"cancelled"})),
            Err(Unconfirmed)
        );
        assert_eq!(
            stop.result(
                &json!({"ok":true,"work_id":ID,"stoppedOperationIds":[],"stoppedOperationCount":1})
            ),
            Err(Unconfirmed)
        );
        assert_eq!(stop.result(&json!({"ok":true,"work_id":ID,"stoppedOperationIds":[],"stoppedOperationCount":0,"duplicate":true})), Ok(TaskControlResult::NoRunningActions));
    }
}
