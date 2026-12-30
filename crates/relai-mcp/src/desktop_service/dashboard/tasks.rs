//! The normal authenticated task history owner performs Work reconciliation.
//! Never shadow its database, inspect the audit log or expose arbitrary HTTP.
use super::{Checked, Dashboard, DashboardSave, Invalid, Route, ServiceSupervisor, Unavailable};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeSet, fmt::Write, path::Path};

mod changes;
mod control;
pub use changes::{TaskChanges, TaskChangesRequest};
pub use control::{PreparedTaskControl, TaskControl, TaskControlResult};
const PAGE_SIZE: usize = 50;

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskCursor {
    id: String,
    updated_at_ms: u64,
}

fn valid_id(id: &str) -> bool {
    id.trim() == id
        && (1..=200).contains(&id.encode_utf16().count())
        && !id.chars().any(char::is_control)
}

impl TaskCursor {
    fn valid(&self) -> bool {
        valid_id(&self.id) && (1..=9_007_199_254_740_991).contains(&self.updated_at_ms)
    }
}

pub(super) fn query(cursor: Option<&TaskCursor>) -> Checked<String> {
    let mut url = format!("/api/tasks/history?limit={PAGE_SIZE}");
    if let Some(cursor) = cursor {
        if !cursor.valid() {
            return Err(Invalid);
        }
        url.push_str("&cursor=");
        for byte in serde_json::to_vec(cursor).map_err(|_| Invalid)? {
            write!(url, "%{byte:02X}").map_err(|_| Invalid)?;
        }
    }
    Ok(url)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskPage {
    tasks: Vec<Task>,
    next_cursor: Option<TaskCursor>,
}

// Display text has already passed through summarizeDashboardTask and its
// secret redactor. Retain only fields rendered in native Tasks. No principal,
// raw request, event, operation parameters, URLs or private output handles.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Task {
    id: String,
    title: String,
    workspace: String,
    status: String,
    resume_status: String,
    validation: String,
    current_activity: String,
    summary: String,
    updated_at: String,
    started_at: String,
    tool_call_count: Option<u64>,
    active_calls: Option<u64>,
    running_operations: usize,
    steps: Vec<Step>,
}

#[derive(Serialize)]
struct Step {
    title: String,
    status: String,
}

fn text(row: &Value, fields: &[&str], limit: usize) -> String {
    fields
        .iter()
        .filter_map(|field| row[*field].as_str())
        .find(|s| !s.trim().is_empty())
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(limit)
        .collect()
}

fn task(row: &Value) -> Checked<Task> {
    let id = row["id"]
        .as_str()
        .filter(|id| valid_id(id))
        .ok_or(Unavailable)?;
    let status = text(row, &["status"], 40);
    if status.is_empty() {
        return Err(Unavailable);
    }
    let mut steps = Vec::new();
    if let Some(plan) = row["plan"]["steps"].as_array() {
        for item in plan.iter().take(50) {
            let status = match item["status"].as_str() {
                Some(s @ ("pending" | "in_progress" | "completed" | "blocked" | "skipped")) => s,
                _ => return Err(Unavailable),
            };
            steps.push(Step {
                title: text(item, &["title"], 300),
                status: status.to_owned(),
            });
        }
    }
    Ok(Task {
        id: id.to_owned(),
        title: text(row, &["title"], 100),
        workspace: text(row, &["workspace"], 200),
        status,
        resume_status: text(row, &["resumeStatus"], 40),
        validation: text(row, &["validation"], 40),
        current_activity: text(row, &["currentActivity", "currentStage"], 500),
        summary: text(row, &["summary", "resultSummary", "errorSummary"], 2000),
        updated_at: text(
            row,
            &[
                "endedAt",
                "completedAt",
                "cancelledAt",
                "inactiveAt",
                "lastActivityAt",
                "updatedAt",
                "startedAt",
                "createdAt",
            ],
            64,
        ),
        started_at: text(row, &["startedAt", "createdAt"], 64),
        tool_call_count: row["toolCallCount"]
            .as_u64()
            .or_else(|| row["calls"].as_u64()),
        active_calls: row["activeCalls"].as_u64(),
        running_operations: row["currentOperations"].as_array().map_or(0, Vec::len),
        steps,
    })
}

fn project(data: &Value, previous: Option<&TaskCursor>) -> Checked<TaskPage> {
    let rows = data["tasks"]
        .as_array()
        .filter(|r| r.len() <= PAGE_SIZE)
        .ok_or(Unavailable)?;
    let tasks = rows.iter().map(task).collect::<Checked<Vec<_>>>()?;
    if tasks
        .iter()
        .map(|task| &task.id)
        .collect::<BTreeSet<_>>()
        .len()
        != tasks.len()
    {
        return Err(Unavailable);
    }
    let next_cursor = match data["page"]["hasMore"].as_bool() {
        Some(false) => None,
        Some(true) => {
            let cursor: TaskCursor = serde_json::from_value(data["page"]["nextCursor"].clone())
                .map_err(|_| Unavailable)?;
            if !cursor.valid()
                || tasks.is_empty()
                || previous.is_some_and(|prior| {
                    cursor.updated_at_ms > prior.updated_at_ms
                        || (cursor.updated_at_ms == prior.updated_at_ms && cursor.id <= prior.id)
                })
            {
                return Err(Unavailable);
            }
            Some(cursor)
        }
        None => return Err(Unavailable),
    };
    Ok(TaskPage { tasks, next_cursor })
}

impl ServiceSupervisor {
    pub fn task_history(
        &mut self,
        state: &Path,
        cursor: Option<TaskCursor>,
    ) -> Result<TaskPage, DashboardSave> {
        if cursor.as_ref().is_some_and(|page| !page.valid()) {
            return Err(Invalid);
        }
        let session = Dashboard::login(self, state)?;
        let (_, body) = session
            .owner
            .exchange(self, Route::Tasks(&session.cookie, cursor.as_ref()))?;
        project(&body, cursor.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn history_is_a_fixed_get_with_one_typed_cursor() {
        assert_eq!(query(None).unwrap(), "/api/tasks/history?limit=50");
        let id = "a&workspace=other#x?ü";
        let cursor = TaskCursor {
            id: id.into(),
            updated_at_ms: 42,
        };
        let path = query(Some(&cursor)).unwrap();
        assert_eq!(path.matches('&').count(), 1);
        assert!(path.starts_with("/api/tasks/history?limit=50&cursor=%7B"));
        assert!(!path.contains(id));
        for id in ["", "\r\nX-Header: 1", &"a".repeat(201)] {
            let invalid = TaskCursor {
                id: id.into(),
                updated_at_ms: 42,
            };
            assert_eq!(query(Some(&invalid)), Err(Invalid));
        }
        assert!(
            serde_json::from_value::<TaskCursor>(
                json!({"id":"task","updatedAtMs":42,"path":"/api/workspaces"})
            )
            .is_err()
        );
    }

    #[test]
    fn history_projects_only_display_fields_and_checks_page_progress() {
        let mut page = json!({"tasks":[{"id":"a", "status":"completed","title":"Done","principalFingerprint":"must-not-cross",
            "objective":"must-not-cross","events":[{"stdout":"must-not-cross"}],
            "plan":{"steps":[{"status":"completed","title":"Run checks","detail":"must-not-cross"}]}}],
            "page":{"hasMore":true,"nextCursor":{"id":"a","updatedAtMs":42}}});
        let first = project(&page, None).unwrap();
        let value = serde_json::to_value(&first).unwrap();
        assert_eq!(value["tasks"][0]["steps"][0]["title"], "Run checks");
        assert!(!value.to_string().contains("must-not-cross"));
        assert!(project(&page, first.next_cursor.as_ref()).is_err());
        page["page"]["nextCursor"]["id"] = json!("b");
        assert!(project(&page, first.next_cursor.as_ref()).is_ok());
        page["page"]["nextCursor"]["updatedAtMs"] = json!(43);
        assert!(project(&page, first.next_cursor.as_ref()).is_err());
        page["page"]["hasMore"] = json!(false);
        assert!(project(&page, None).unwrap().next_cursor.is_none());
        page["tasks"] = json!([{"id":"a","status":"completed"},{"id":"a","status":"running"}]);
        assert!(project(&page, None).is_err());
    }
}
