//! One startup-selected retained Changes row from the existing sealed History
//! source. This is not a file reader, search, workspace resolver or Git probe.
use super::{DashboardHistory, Result, seal_unchanged};
use crate::released_task_files::{Fault, MAX_RECORD_BYTES, ROUTE, Scope};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

const REFUSED: &str = "The selected Dashboard Changes record is unavailable.";

/// Exact owner-selected task metadata. The authenticated Dashboard router must
/// enforce cookie authorization before it calls this capability.
#[derive(Clone)]
pub struct DashboardTaskFiles {
    history: DashboardHistory,
    scope: Scope,
    workspace: String,
    principal: String,
}

impl DashboardHistory {
    /// Bind startup owner selection to the existing exact closed source. No
    /// request argument can create or broaden this capability.
    pub fn grant_task_files(
        &self,
        task: &str,
        workspace: &str,
        principal_fingerprint: &str,
    ) -> Result<DashboardTaskFiles> {
        let scope = Scope::new(task, workspace, principal_fingerprint).map_err(|_| REFUSED)?;
        let grant = DashboardTaskFiles {
            history: self.clone(),
            scope,
            workspace: workspace.into(),
            principal: principal_fingerprint.into(),
        };
        // Prove that the selected snapshot actually contains the supported row.
        // Do not cache the candidate or any result across later seal changes.
        grant.project()?;
        Ok(grant)
    }
}

impl DashboardTaskFiles {
    pub const ROUTE: &'static str = ROUTE;

    /// GET only after authorization and exact route match. Unknown query names
    /// and unapproved tasks do not reach the database.
    pub fn get(&self, query: Option<&str>) -> (u16, Value) {
        if let Err(reason) = self.scope.authorize_query(query) {
            return reason.response();
        }
        match self.project() {
            Ok(body) => (200, body),
            Err(_) => Fault::Unavailable.response(),
        }
    }

    fn project(&self) -> Result<Value> {
        // open checks the private file, sidecar absence and the original seal.
        // The initial DashboardHistory constructor already verified exact
        // release schema/version and integrity for this same closed identity.
        let db = self.history.open()?;
        let read = db.unchecked_transaction().map_err(|_| REFUSED)?;
        let evidence = read_evidence(&read, self.scope.task(), &self.workspace, &self.principal)
            .map_err(|_| REFUSED)?
            .ok_or(REFUSED)?;
        let body = self
            .scope
            .project(&evidence, |_| true)
            .map_err(|_| REFUSED)?;
        drop(read);
        drop(db);
        seal_unchanged(&self.history)?;
        Ok(body)
    }
}

fn read_evidence(
    db: &Connection,
    task: &str,
    workspace: &str,
    principal: &str,
) -> rusqlite::Result<Option<String>> {
    // The materialized one-row bound comes before JSON parsing. CASE ensures
    // malformed JSON is rejected without evaluating JSON operations on it.
    // The outer projection never materializes unrelated private record fields
    // in the service. No candidate row is returned until every identity fits.
    db.query_row(
        "WITH bounded(payload) AS MATERIALIZED (
             SELECT payload FROM task_history
             WHERE id=?1 AND typeof(payload)='text' AND length(CAST(payload AS BLOB))<=?4
         ), approved(payload) AS MATERIALIZED (
             SELECT payload FROM bounded
             WHERE CASE WHEN json_valid(payload)=1 THEN
                 json_type(payload,'$.version')='integer' AND json_extract(payload,'$.version')=3
                 AND json_extract(payload,'$.id')=?1
                 AND json_extract(payload,'$.taskId')=?1
                 AND json_extract(payload,'$.sessionId')=?1
                 AND json_extract(payload,'$.workspace')=?2
                 AND json_extract(payload,'$.principalFingerprint')=?3
                 AND json_extract(payload,'$.status') IN ('completed','failed','cancelled')
             ELSE 0 END
         )
         SELECT json_object(
             'version',3,'id',?1,'taskId',?1,'sessionId',?1,'workspace',?2,'principalFingerprint',?3,
             'status',json_extract(payload,'$.status'),
             'changedFiles',json_extract(payload,'$.changedFiles'),
             'changedFilesTruncated',json(CASE coalesce(json_type(payload,'$.changedFilesTruncated'),'missing')
                 WHEN 'true' THEN 'true' WHEN 'false' THEN 'false' WHEN 'missing' THEN 'false' ELSE 'null' END),
             'commitHead',json_extract(payload,'$.commitHead'),'commitHeads',json_extract(payload,'$.commitHeads')
         ) FROM approved",
        params![task, workspace, principal, MAX_RECORD_BYTES as i64],
        |row| row.get(0),
    )
    .optional()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const TASK: &str = "owned-change-fixture";
    const WORKSPACE: &str = "workspace";
    const PRINCIPAL: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

    fn fixture() -> (Connection, Value) {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE task_history (id TEXT PRIMARY KEY, payload TEXT NOT NULL);")
            .unwrap();
        let evidence = json!({
            "id":TASK,"taskId":TASK,"sessionId":TASK,"version":3,
            "workspace":WORKSPACE,"principalFingerprint":PRINCIPAL,"status":"completed",
            "changedFiles":["src/picked.rs", ".env.credentials"],
            "title":"PRIVATE_TITLE", "events":[{"output":"PRIVATE_EVENT"}]
        });
        (db, evidence)
    }

    fn save(db: &Connection, evidence: &Value) {
        db.execute(
            "INSERT OR REPLACE INTO task_history (id,payload) VALUES (?,?)",
            params![TASK, evidence.to_string()],
        )
        .unwrap();
    }

    #[test]
    fn sql_filters_identity_before_projecting_only_needed_retained_columns() {
        let (db, row) = fixture();
        save(&db, &row);
        let safe = read_evidence(&db, TASK, WORKSPACE, PRINCIPAL)
            .unwrap()
            .unwrap();
        assert!(!safe.contains("PRIVATE_TITLE"));
        assert!(!safe.contains("PRIVATE_EVENT"));
        let candidate: Value = serde_json::from_str(&safe).unwrap();
        assert_eq!(candidate["changedFiles"], row["changedFiles"]);
        assert_eq!(candidate["changedFilesTruncated"], false);
        let scope = Scope::new(TASK, WORKSPACE, PRINCIPAL).unwrap();
        let out = scope.project(&safe, |_| true).unwrap();
        assert_eq!(out["files"], json!(["src/picked.rs"]));
        assert_eq!(out["historyMode"], "unavailable");
        assert_eq!(out["historyAvailable"], false);
        assert!(
            read_evidence(&db, TASK, "workspace-other", PRINCIPAL)
                .unwrap()
                .is_none()
        );
        assert!(
            read_evidence(&db, "other", WORKSPACE, PRINCIPAL)
                .unwrap()
                .is_none()
        );
        assert!(
            read_evidence(&db, TASK, WORKSPACE, "wrong")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn sql_declines_nonterminal_malformed_oversize_and_laundered_identity() {
        let (db, row) = fixture();
        for (field, replacement) in [
            ("version", json!("3")),
            ("status", json!("running")),
            ("id", json!("sibling")),
            ("taskId", json!("sibling")),
            ("sessionId", json!("sibling")),
            ("workspace", json!("/outside")),
            ("principalFingerprint", json!("another")),
            ("title", json!("x".repeat(MAX_RECORD_BYTES))),
        ] {
            let mut invalid = row.clone();
            invalid[field] = replacement;
            save(&db, &invalid);
            assert!(
                read_evidence(&db, TASK, WORKSPACE, PRINCIPAL)
                    .unwrap()
                    .is_none()
            );
        }
        db.execute(
            "UPDATE task_history SET payload=? WHERE id=?",
            params!["{ broken", TASK],
        )
        .unwrap();
        assert!(
            read_evidence(&db, TASK, WORKSPACE, PRINCIPAL)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn strict_boolean_and_unverified_commit_hints_survive_sql_json_representation() {
        let (db, mut row) = fixture();
        let scope = Scope::new(TASK, WORKSPACE, PRINCIPAL).unwrap();
        row["changedFilesTruncated"] = json!(true);
        save(&db, &row);
        let one = || {
            read_evidence(&db, TASK, WORKSPACE, PRINCIPAL)
                .unwrap()
                .unwrap()
        };
        assert_eq!(scope.project(&one(), |_| true).unwrap()["truncated"], true);
        row["changedFilesTruncated"] = json!(1);
        save(&db, &row);
        assert_eq!(scope.project(&one(), |_| true), Err(Fault::Unavailable));
        row["changedFilesTruncated"] = json!(false);
        let no_commit = scope.project(&one(), |_| true).unwrap();
        row["commitHead"] = json!("a".repeat(40));
        row["commitHeads"] = json!(["b".repeat(40), "c".repeat(64)]);
        save(&db, &row);
        let from_receipt = scope.project(&one(), |_| true).unwrap();
        assert_eq!(from_receipt, no_commit);
        assert_eq!(from_receipt["commitHead"], "");
        assert_eq!(from_receipt["commitHeads"], json!([]));
        assert_eq!(from_receipt["commitSource"], "");
        row["commitHeads"] = json!(true);
        save(&db, &row);
        assert_eq!(scope.project(&one(), |_| true), Err(Fault::Unavailable));
    }
}
