//! Released Dashboard Changes index, limited to the unavailable-history branch
//! of a single owner-selected retained task. This projector cannot open state,
//! resolve workspaces, read worktree files, verify commits, or execute Git.
//! A caller must separately enforce the Dashboard cookie and sealed row source.
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

pub(crate) const ROUTE: &str = "/api/tasks/files";
pub(crate) const MAX_RECORD_BYTES: usize = 1024 * 1024;
const MAX_QUERY_BYTES: usize = 1024;
const MAX_PATH_BYTES: usize = 240;
const MAX_RETURNED_PATHS: usize = 200;
const MAX_RECORD_PATHS: usize = 500;
const MAX_OUTPUT_BYTES: usize = 224 * 1024;
const MAX_RECORDED_COMMIT_HINTS: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Fault {
    QueryRequired,
    InvalidQuery,
    Unavailable,
}

impl Fault {
    pub(crate) fn response(self) -> (u16, Value) {
        let error = match self {
            Self::QueryRequired => "task is required.",
            Self::InvalidQuery => "The Changes files request is invalid.",
            Self::Unavailable => "The selected Rel.AI task no longer exists.",
        };
        (400, json!({"ok":false,"error":error}))
    }
}

/// Mint only from explicit owner startup selection, never from a request,
/// inferred configured aliases, or a task row read from the database.
#[derive(Clone)]
pub(crate) struct Scope {
    task: String,
    workspace: String,
    owner: String,
}

impl Scope {
    pub(crate) fn new(task: &str, workspace: &str, owner: &str) -> Result<Self, Fault> {
        if !(1..=160).contains(&task.len())
            || !task
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            || !(1..=128).contains(&workspace.len())
            || workspace.trim() != workspace
            || !workspace
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'_' | b'-' | b'.'))
            || matches!(workspace, "." | "..")
            || owner.len() != 43
            || !URL_SAFE_NO_PAD
                .decode(owner)
                .is_ok_and(|decoded| decoded.len() == 32)
        {
            return Err(Fault::Unavailable);
        }
        Ok(Self {
            task: task.into(),
            workspace: workspace.into(),
            owner: owner.into(),
        })
    }

    pub(crate) fn task(&self) -> &str {
        &self.task
    }

    /// Confirm exact request identity before opening the already-approved state
    /// database. A query does not choose an owner, workspace, path, or read mode.
    pub(crate) fn authorize_query(&self, query: Option<&str>) -> Result<(), Fault> {
        let query = query.unwrap_or_default();
        if query.len() > MAX_QUERY_BYTES {
            return Err(Fault::InvalidQuery);
        }
        let mut pairs = url::form_urlencoded::parse(query.as_bytes());
        let Some((key, value)) = pairs.next() else {
            return Err(Fault::QueryRequired);
        };
        if key != "task" || pairs.next().is_some() {
            return Err(Fault::InvalidQuery);
        }
        if value.is_empty() {
            return Err(Fault::QueryRequired);
        }
        if value != self.task {
            return Err(Fault::Unavailable);
        }
        Ok(())
    }

    /// Pure projection from the same exact immutable retained row. Do not pass
    /// the generic public History view here (it omits the ownership identity).
    pub(crate) fn project(
        &self,
        raw: &str,
        eligible: impl Fn(&str) -> bool,
    ) -> Result<Value, Fault> {
        if raw.len() > MAX_RECORD_BYTES {
            return Err(Fault::Unavailable);
        }
        let row: Value = serde_json::from_str(raw).map_err(|_| Fault::Unavailable)?;
        if row["version"] != 3
            || ["id", "taskId", "sessionId"]
                .iter()
                .any(|k| row[k] != self.task)
            || row["workspace"] != self.workspace
            || row["principalFingerprint"] != self.owner
        {
            return Err(Fault::Unavailable);
        }
        let status = row["status"]
            .as_str()
            .filter(|s| matches!(*s, "completed" | "failed" | "cancelled"))
            .ok_or(Fault::Unavailable)?;
        // The metadata-only startup grant can report the files recorded for
        // this exact owner/task whether recording included syntactic Git hints
        // or not. It cannot resolve those values: all projected revisions and
        // diff evidence remain unavailable. The exclusive verified Diff role
        // does not use this projector or fall back to it.
        if !recorded_commit_hints_are_bounded(&row) {
            return Err(Fault::Unavailable);
        }
        let scanned = row["changedFiles"]
            .as_array()
            .filter(|v| !v.is_empty() && v.len() <= MAX_RECORD_PATHS)
            .ok_or(Fault::Unavailable)?;
        let retained_truncated = match row.get("changedFilesTruncated") {
            None => false,
            Some(Value::Bool(flag)) => *flag,
            _ => return Err(Fault::Unavailable),
        };
        let mut seen = BTreeSet::new();
        let mut entries = Vec::new();
        let mut truncated = retained_truncated;
        for entry in scanned {
            let name = entry.as_str().ok_or(Fault::Unavailable)?;
            if !literal_visible_path(name) || !eligible(name) || !seen.insert(name) {
                continue;
            }
            if entries.len() == MAX_RETURNED_PATHS {
                truncated = true;
                continue;
            }
            entries.push(name);
        }
        if entries.is_empty() {
            return Err(Fault::Unavailable);
        }
        let changed_status: Map<String, Value> = entries
            .iter()
            .map(|name| {
                (
                    (*name).to_owned(),
                    json!({"code":"?","label":"Recorded file (diff unverified)","tone":"neutral","historyMode":"unavailable"}),
                )
            })
            .collect();
        let output = json!({
            "ok":true,"work_id":self.task,"workspace":self.workspace,
            "workspaceMode":"visible","integrationStatus":"not_applicable","status":status,
            "readOnly":true,"writable":false,"files":entries,"changedFiles":entries,
            "changedFileStatuses":changed_status,"changedFileCount":entries.len(),"fileCount":entries.len(),
            "historyMode":"unavailable","historyAvailable":false,
            "commitHead":"","commitHeads":[],"commitSource":"","truncated":truncated
        });
        if serde_json::to_vec(&output)
            .map_err(|_| Fault::Unavailable)?
            .len()
            > MAX_OUTPUT_BYTES
        {
            return Err(Fault::Unavailable);
        }
        Ok(output)
    }
}

fn recorded_commit_hints_are_bounded(row: &Value) -> bool {
    let candidate =
        |s: &str| matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit());
    let head = match row.get("commitHead") {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.is_empty() || candidate(s),
        _ => false,
    };
    head && match row.get("commitHeads") {
        None | Some(Value::Null) => true,
        Some(Value::Array(hints)) => {
            hints.len() <= MAX_RECORDED_COMMIT_HINTS
                && hints.iter().all(|v| v.as_str().is_some_and(candidate))
        }
        _ => false,
    }
}

// Lexical-only path policy before any caller refinement. Do not normalize
// spelling into a new authorized label. No file exists/read probe is used.
fn literal_visible_path(path: &str) -> bool {
    if path.is_empty()
        || path.len() > MAX_PATH_BYTES
        || path.trim() != path
        || path.contains(['\\', ':'])
        || path.chars().any(|c| {
            c.is_control()
                || matches!(c,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{feff}')
        })
        || path.split('/').any(|part| part.trim() != part)
    {
        return false;
    }
    let folded = path.to_ascii_lowercase();
    let leaf = folded.rsplit('/').next().unwrap_or_default();
    let blocked_component = folded.split('/').any(|segment| {
        matches!(
            segment,
            "" | "."
                | ".."
                | ".git"
                | ".relai"
                | ".rel-ai-mcp"
                | ".rel-ai-mcp-state"
                | ".cache"
                | "node_modules"
                | "target"
                | "dist"
                | "build"
                | ".ssh"
                | ".aws"
                | ".azure"
                | ".kube"
                | "secret"
                | "secrets"
                | "credential"
                | "credentials"
        ) || segment == ".env"
            || segment.starts_with(".env.")
            || segment.starts_with(".env-")
    });
    let blocked_leaf = matches!(
        leaf,
        "id_rsa" | "id_ed25519" | ".npmrc" | ".pypirc" | ".netrc" | "kubeconfig"
    ) || [
        ".env.",
        ".env-",
        "secret.",
        "secrets.",
        "credential.",
        "credentials.",
    ]
    .iter()
    .any(|prefix| leaf.starts_with(prefix))
        || [".pem", ".key", ".p12", ".pfx"]
            .iter()
            .any(|ext| leaf.ends_with(ext))
        || (leaf.ends_with(".json")
            && ["firebase-adminsdk", "service-account"]
                .iter()
                .any(|p| leaf.starts_with(p)));
    !(blocked_component || blocked_leaf)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TASK: &str = "task-fixed";
    const WORKSPACE: &str = "workspace-fixed";
    fn owner() -> String {
        URL_SAFE_NO_PAD.encode([0x45; 32])
    }

    fn authority() -> Scope {
        Scope::new(TASK, WORKSPACE, &owner()).unwrap()
    }

    fn record(changes: Value) -> Value {
        json!({"version":3,"id":TASK,"taskId":TASK,"sessionId":TASK,"workspace":WORKSPACE,
            "principalFingerprint":owner(),"status":"completed","changedFiles":changes})
    }

    #[test]
    fn request_and_retained_identity_are_exact() {
        let scope = authority();
        assert_eq!(scope.task(), TASK);
        assert!(scope.authorize_query(Some("task=task-fixed")).is_ok());
        assert!(scope.authorize_query(Some("task=task%2Dfixed")).is_ok());
        for query in [
            None,
            Some(""),
            Some("task="),
            Some("workspace=workspace-fixed"),
            Some("task=task-fixed&workspace=workspace-fixed"),
            Some("task=task-fixed&task=task-fixed"),
            Some("task=other"),
            Some("task=task-fixed+"),
            Some("task=../task-fixed"),
        ] {
            assert!(scope.authorize_query(query).is_err(), "{query:?}");
        }
        for (key, value) in [
            ("principalFingerprint", json!("different")),
            ("workspace", json!("workspace-OTHER")),
            ("sessionId", json!("another-task")),
            ("status", json!("running")),
            ("version", json!(2)),
            ("commitHead", json!("/path/never/inspected")),
            ("commitHeads", json!([{"head":"arbitrary"}])),
        ] {
            let mut input = record(json!(["safe.rs"]));
            input[key] = value;
            assert_eq!(
                scope.project(&input.to_string(), |_| unreachable!()),
                Err(Fault::Unavailable)
            );
        }
    }

    #[test]
    fn exact_retained_unavailable_metadata_never_echoes_outside_or_protected() {
        let scope = authority();
        let mut value = record(json!([
            "src/format.rs",
            "docs/café.md",
            "deleted-but-recorded.txt",
            "src/format.rs",
            "../escape.txt",
            "/absolute.txt",
            "src\\alias.txt",
            "./bad.txt",
            "src/dangling/",
            "target/generated.txt",
            "src/almost\u{202e}.txt",
            ".env.protected"
        ]));
        value["changedFilesTruncated"] = json!(true);
        value["title"] = json!("PRIVATE_NOT_RETURNED");
        let result = scope.project(&value.to_string(), |_| true).unwrap();
        assert_eq!(
            result["changedFiles"],
            json!(["src/format.rs", "docs/café.md", "deleted-but-recorded.txt"])
        );
        assert_eq!(result["files"], result["changedFiles"]);
        assert_eq!(result["changedFileCount"], 3);
        assert_eq!(result["historyAvailable"], false);
        assert_eq!(result["readOnly"], true);
        assert_eq!(result["writable"], false);
        assert_eq!(result["truncated"], true);
        assert_eq!(
            result["changedFileStatuses"]["deleted-but-recorded.txt"],
            json!({
                "code":"?","label":"Recorded file (diff unverified)","tone":"neutral","historyMode":"unavailable"
            })
        );
        for hidden in [
            "escape",
            "absolute",
            "alias",
            "dangling",
            "generated",
            "almost",
            "protected",
            "principalFingerprint",
            "PRIVATE_NOT_RETURNED",
        ] {
            assert!(!result.to_string().contains(hidden), "{hidden}");
        }
    }

    #[test]
    fn recorded_git_hints_do_not_change_stock_fallback_or_escape() {
        let scope = authority();
        let baseline = record(json!(["src/a.ts", "docs/plan.md", "old-but-recorded.txt"]));
        let projected = scope.project(&baseline.to_string(), |_| true).unwrap();
        let mut v = baseline.clone();
        let a = "01ab".repeat(10);
        let b = "234f".repeat(10);
        let c = "568a".repeat(16);
        v["commitHead"] = json!(a);
        v["commitHeads"] = json!([b, c]);
        let candidate = scope.project(&v.to_string(), |_| true).unwrap();
        assert_eq!(candidate, projected);
        let wire = candidate.to_string();
        for hidden in [a, b, c] {
            assert!(!wire.contains(&hidden));
        }
        for field in [
            "additions",
            "deletions",
            "baseAvailable",
            "content",
            "sha256",
            "principalFingerprint",
        ] {
            assert!(!wire.contains(field));
        }

        for bad in [
            json!({"commitHead":"sensitive-hint"}),
            json!({"commitHead":42}),
            json!({"commitHeads":"a"}),
            json!({"commitHeads":[null]}),
            json!({"commitHeads":[true]}),
            json!({"commitHeads":["f".repeat(39)]}),
            json!({"commitHead":"f".repeat(41)}),
            json!({"commitHeads":["f".repeat(63)]}),
            json!({"commitHeads":["f".repeat(65)]}),
            json!({"commitHeads":[format!("{}x","f".repeat(39))]}),
            json!({"commitHeads":vec!["f".repeat(40);MAX_RECORDED_COMMIT_HINTS+1]}),
        ] {
            let mut invalid = baseline.clone();
            invalid
                .as_object_mut()
                .unwrap()
                .extend(bad.as_object().unwrap().clone());
            assert_eq!(
                scope.project(&invalid.to_string(), |_| unreachable!()),
                Err(Fault::Unavailable)
            );
        }
    }

    #[test]
    fn bounds_retained_projection_and_refuses_non_records() {
        let scope = authority();
        let many: Vec<_> = (0..220).map(|n| format!("src/item{n:03}.rs")).collect();
        let result = scope
            .project(&record(json!(many)).to_string(), |_| true)
            .unwrap();
        assert_eq!(result["fileCount"], 200);
        assert_eq!(result["truncated"], true);
        for change in [
            json!([]),
            json!(["../hidden"]),
            json!([{"path":"safe.rs"}]),
            json!(vec!["safe.rs"; 501]),
        ] {
            assert_eq!(
                scope.project(&record(change).to_string(), |_| true),
                Err(Fault::Unavailable)
            );
        }
        assert_eq!(
            scope.project(&" ".repeat(MAX_RECORD_BYTES + 1), |_| true),
            Err(Fault::Unavailable)
        );
    }
}
