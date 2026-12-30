//! Metadata-only projection of the existing authenticated Changes endpoint.
//! No IPC field can name a file, root, command, URL, revision or diff.
use super::{TaskCursor, project};
use crate::{
    desktop_service::{
        ServiceSupervisor,
        dashboard::{Checked, Dashboard, DashboardSave, Route, sources, valid_alias},
    },
    installed_action_protocol::uuid,
};
use DashboardSave::{Conflict, Invalid, Unavailable};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeSet, path::Path};

const MAX_CHANGED_FILES: usize = 500;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TaskChangesRequest {
    id: String,
    workspace: String,
    cursor: Option<TaskCursor>,
}

#[derive(Serialize)]
pub struct TaskChanges {
    id: String,
    workspace: String,
    files: Vec<ChangedFile>,
    truncated: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChangedFile {
    path: String,
    code: String,
    history_mode: String,
    additions: Option<u64>,
    deletions: Option<u64>,
}

impl TaskChangesRequest {
    fn valid(&self) -> bool {
        uuid(&self.id)
            && valid_alias(&self.workspace)
            && self.cursor.as_ref().is_none_or(TaskCursor::valid)
    }

    fn workspace(
        &self,
        session: &Dashboard,
        service: &mut ServiceSupervisor,
    ) -> Checked<Vec<String>> {
        // Re-resolve the page and configured project. A removed project or a
        // stale page must never fall back to a path or the first project.
        let (_, body) = session
            .owner
            .exchange(service, Route::Tasks(&session.cookie, self.cursor.as_ref()))?;
        let page = project(&body, self.cursor.as_ref())?;
        if !page
            .tasks
            .iter()
            .any(|task| task.id == self.id && task.workspace == self.workspace)
        {
            return Err(Conflict);
        }
        sources(&session.projects(service)?, &self.workspace)?.ok_or(Conflict)
    }

    fn project(&self, data: &Value) -> Checked<TaskChanges> {
        let paths = data["changedFiles"]
            .as_array()
            .filter(|paths| paths.len() <= MAX_CHANGED_FILES)
            .ok_or(Unavailable)?;
        if data["ok"] != true
            || data["work_id"] != self.id
            || data["workspace"] != self.workspace
            || data["readOnly"] != true
            || data["writable"] != false
            || data["workspaceMode"] != "visible"
            || data["changedFileCount"].as_u64() != Some(paths.len() as u64)
        {
            return Err(Unavailable);
        }
        let statuses = data["changedFileStatuses"].as_object().ok_or(Unavailable)?;
        let mut truncated = data["truncated"].as_bool().ok_or(Unavailable)?;
        let mut seen = BTreeSet::new();
        let mut files = Vec::with_capacity(paths.len());
        for value in paths {
            let path = value.as_str().ok_or(Unavailable)?;
            if !relai_read_action::ordinary_navigation_label(path) {
                truncated = true;
                continue;
            }
            if !seen.insert(path) {
                return Err(Unavailable);
            }
            let status = statuses.get(path).ok_or(Unavailable)?;
            let history_mode = status["historyMode"].as_str().ok_or(Unavailable)?;
            let code = status["code"].as_str().ok_or(Unavailable)?;
            match (history_mode, code) {
                ("unavailable", "?")
                | ("live" | "committed", "U" | "!" | "R" | "C" | "A" | "D" | "M" | "T") => (),
                _ => return Err(Unavailable),
            }
            let lines = |key: &str| status[key].as_u64().filter(|n| *n <= 9_007_199_254_740_991);
            let (additions, deletions) = match (lines("additions"), lines("deletions")) {
                (Some(a), Some(d)) if history_mode != "unavailable" => (Some(a), Some(d)),
                _ => (None, None),
            };
            files.push(ChangedFile {
                path: path.to_owned(),
                code: code.to_owned(),
                history_mode: history_mode.to_owned(),
                additions,
                deletions,
            });
        }
        Ok(TaskChanges {
            id: self.id.clone(),
            workspace: self.workspace.clone(),
            files,
            truncated,
        })
    }
}

impl ServiceSupervisor {
    pub fn task_changes(
        &mut self,
        state: &Path,
        request: TaskChangesRequest,
    ) -> Checked<TaskChanges> {
        if !request.valid() {
            return Err(Invalid);
        }
        let session = Dashboard::login(self, state)?;
        let before = request.workspace(&session, self)?;
        let (_, body) = session
            .owner
            .exchange(self, Route::TaskChanges(&session.cookie, &request.id))?;
        let changes = request.project(&body)?;
        if request.workspace(&session, self)? != before {
            return Err(Conflict);
        }
        session.reauthorize(self, state)?;
        Ok(changes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ID: &str = "74f99a09-e568-4bf6-b6a9-a7cea282d1f5";

    #[test]
    fn metadata_only_route_and_selection_cannot_request_file_contents() {
        let query = Route::TaskChanges("demo", ID).encode(3456).unwrap();
        assert!(query.starts_with(&format!("GET /api/tasks/files?task={ID} HTTP/1.1\r\n")));
        assert!(!query.contains("diff"));
        assert_eq!(
            Route::TaskChanges("demo", "x&file=.env").encode(3456),
            Err(Invalid)
        );
        for extra in ["file", "path", "uri", "token", "root", "diff", "command"] {
            let mut q = json!({"id":ID,"workspace":"repo"});
            q[extra] = json!("cannot-cross");
            assert!(serde_json::from_value::<TaskChangesRequest>(q).is_err());
        }
        for workspace in ["", "@filesystem", "/tmp/demo", "..", "constructor"] {
            let q: TaskChangesRequest =
                serde_json::from_value(json!({"id":ID,"workspace":workspace})).unwrap();
            assert!(!q.valid());
        }
    }

    #[test]
    fn metadata_rejects_mismatches_and_drops_private_names_and_raw_blobs() {
        let q: TaskChangesRequest =
            serde_json::from_value(json!({"id":ID,"workspace":"repo"})).unwrap();
        let mut data = json!({"ok":true,"work_id":ID,"workspace":"repo","workspaceMode":"visible","readOnly":true,
           "writable":false,"truncated":false,"changedFiles":["src/café.ts","recorded.rs","committed.rs",".env","../hidden",".relai/key",".git/config","C:\\private","/abs"], "changedFileCount":9,
           "commitHead":"must-not-cross", "content":"must-not-cross","changedFileStatuses":{
             "src/café.ts":{"historyMode":"live","code":"M","additions":2,"deletions":1,"label":"must-not-cross"},
             "recorded.rs":{"historyMode":"unavailable","code":"?","additions":42,"deletions":23},
             "committed.rs":{"historyMode":"committed","code":"A","patch":"must-not-cross"}}});
        let view = serde_json::to_value(q.project(&data).unwrap()).unwrap();
        assert_eq!(view["truncated"], true);
        assert_eq!(view["files"].as_array().unwrap().len(), 3);
        assert_eq!(view["files"][0]["additions"], 2);
        assert_eq!(view["files"][1]["additions"], Value::Null);
        assert_eq!(view["files"][2]["historyMode"], "committed");
        assert!(!view.to_string().contains("must-not-cross"));
        for (key, value) in [
            ("readOnly", json!(false)),
            ("writable", json!(true)),
            ("workspace", json!("other")),
            ("work_id", json!("other")),
            ("truncated", Value::Null),
        ] {
            let mut bad = data.clone();
            bad[key] = value;
            assert!(q.project(&bad).is_err());
        }
        data["changedFiles"] = json!(vec!["one"; 501]);
        data["changedFileCount"] = json!(501);
        assert!(q.project(&data).is_err());
    }
}
