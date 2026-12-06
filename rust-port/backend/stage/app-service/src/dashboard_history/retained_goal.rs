//! Exact selected stopped Goal task details from a sealed, evidence-empty cut.
//! No ordinary History registration, lookup or actor authority is implied.
#[path = "../retained_goal_details.rs"]
mod retained_goal_details;
use super::{
    DashboardHistory, Result, absent, normalized_record, public_session, sanitize, seal_unchanged,
};
use retained_goal_details::{Fault, GoalSelection, read_with};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use std::collections::HashSet;

const REFUSED: &str = "The selected retained Goal details are unavailable.";
const MAX_QUERY: usize = 16_384;
const MAX_SAFE: u64 = 9_007_199_254_740_991;

#[derive(Clone)]
pub struct DashboardRetainedGoal {
    history: DashboardHistory,
    selection: GoalSelection,
    task: String,
}

impl DashboardHistory {
    /// Take this only from a separately owner-selected and already sealed
    /// source. Do not adopt it into the general History list or live Work.
    pub fn grant_retained_goal(
        &self,
        task: &str,
        fingerprint: &str,
    ) -> Result<DashboardRetainedGoal> {
        let selection = GoalSelection::projectless(task, fingerprint).map_err(|_| REFUSED)?;
        let result = DashboardRetainedGoal {
            history: self.clone(),
            selection,
            task: task.into(),
        };
        result.project()?;
        Ok(result)
    }
}

fn error(status: u16, message: &str) -> (u16, Value) {
    (status, json!({"ok": false, "error": message}))
}

impl DashboardRetainedGoal {
    pub const ROUTE: &'static str = "/api/tasks/session";

    /// Only the existing Dashboard cookie-authenticated GET may call this.
    /// A recognized unavailable ID must never fall through to another view.
    pub fn get(&self, query: Option<&str>) -> Option<(u16, Value)> {
        let query = query.unwrap_or_default();
        if query.len() > MAX_QUERY {
            return Some(error(400, "History query is too large."));
        }
        let mut task = None;
        let mut activity_only = false;
        let mut unsupported = false;
        let mut invalid = false;
        let mut names = HashSet::new();
        for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
            if key == "task" {
                if task.replace(value).is_some() {
                    return Some(error(400, "Exactly one task is required."));
                }
                continue;
            }
            if !names.insert(key.clone()) {
                invalid = true;
            }
            match key.as_ref() {
                "activityOnly" if value == "0" => (),
                "activityOnly" if value == "1" => activity_only = true,
                "activityLimit" | "activityCursor" | "trace" => unsupported = true,
                _ => invalid = true,
            }
        }
        let Some(task) = task.filter(|value| !value.trim().is_empty()) else {
            return Some(error(400, "task is required."));
        };
        if task.trim() != self.task {
            return None;
        }
        if invalid {
            return Some(error(400, "Invalid retained Goal details query."));
        }
        if unsupported {
            return Some(error(501, "Goal activity and trace are unavailable."));
        }
        // The released renderer requests the first activity page when a summary
        // is already visible. Only the independently admitted exact terminal
        // task can prove a genuinely empty page. Never inspect legacy files:
        // their presence means their events could still be pending import.
        if activity_only && !absent(&self.history.directory, "sessions") {
            return Some(error(503, REFUSED));
        }
        Some(match self.project() {
            Ok(mut view) if activity_only => {
                if !absent(&self.history.directory, "sessions") {
                    return Some(error(503, REFUSED));
                }
                // project() rechecks the selected task, owner, projectless
                // receipts, raw/indexed event absence and generation. Return
                // only its existing allowlisted Goal facts, never the session.
                (200, json!({"ok":true,"goalMode":view["session"]["goalMode"].take(),
                    "activity":{"entries":[],"page":{"hasMore":false,"nextCursor":null,"totalCount":0}}}))
            }
            Ok(view) => (200, view),
            Err(_) => error(503, REFUSED),
        })
    }

    fn no_audit(&self) -> Result<()> {
        // Same released closed-source audit locations used by History.
        if ["audit.jsonl", "audit.jsonl.1"]
            .iter()
            .all(|file| absent(&self.history.directory, file))
        {
            Ok(())
        } else {
            Err(REFUSED)
        }
    }

    fn project(&self) -> Result<Value> {
        self.no_audit()?;
        let db = self.history.open()?;
        let body = read_with(&db, &self.selection, &self.task, |db, raw, goal| {
            evidence_empty(db, raw, &self.task)?;
            let task = normalized_record(raw, &self.task).ok_or(Fault::Unavailable)?;
            project_session(&public_session(task), goal)
        })
        .map_err(|_| REFUSED)?;
        drop(db);
        seal_unchanged(&self.history)?;
        self.no_audit()?;
        Ok(body)
    }
}

fn evidence_empty(db: &Connection, raw: &str, task: &str) -> std::result::Result<(), Fault> {
    // Validate what this renderer would otherwise portray as empty. Never
    // parse, return or execute any task event or file-operation payload.
    let v: Value = serde_json::from_str(raw).map_err(|_| Fault::Unavailable)?;
    let absent_array = |key| v[key].is_null() || v[key].as_array().is_some_and(Vec::is_empty);
    let absent_count = |key| v[key].is_null() || v[key] == 0;
    let absent_text = |key| v[key].is_null() || v[key] == "";
    let absent_flag = |key| v[key].is_null() || v[key] == false;
    if ![
        "events",
        "workflowEvidence",
        "changedFiles",
        "commitHeads",
        "currentOperations",
        "backgroundOperations",
    ]
    .into_iter()
    .all(absent_array)
        || ![
            "changedFileCount",
            "productChangedFileCount",
            "supportArtifactCount",
            "toolCallCount",
            "calls",
            "successfulToolCallCount",
            "failedToolCallCount",
            "failures",
            "activeCalls",
        ]
        .into_iter()
        .all(absent_count)
        || !["commitHead", "validationFingerprint"]
            .into_iter()
            .all(absent_text)
        || !["changedFilesTruncated", "committed", "pushed", "prDrafted"]
            .into_iter()
            .all(absent_flag)
        || !v["backgroundOperation"].is_null()
        || db
            .query_row(
                "SELECT 1 FROM main.task_history_events WHERE task_id=? LIMIT 1",
                [task],
                |_| Ok(()),
            )
            .optional()?
            .is_some()
    {
        return Err(Fault::Unavailable);
    }
    Ok(())
}

fn display(value: &Value, max: usize) -> Option<String> {
    let s = value.as_str()?;
    let lower = s.to_ascii_lowercase();
    if s.contains(['/', '\\'])
        || ["%2f", "%5c", "file:", "http:", "https:"]
            .iter()
            .any(|p| lower.contains(p))
        || s.split_whitespace().any(|token| {
            let b = token.as_bytes();
            b.len() >= 32 || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
        })
    {
        return None;
    }
    Some(sanitize(s, max))
}

fn date(v: &Value) -> Option<Value> {
    if v.as_u64()
        .is_some_and(|n| (1..=8_640_000_000_000_000).contains(&n))
    {
        return Some(v.clone());
    }
    let s = v.as_str()?.as_bytes();
    let delimiters = |i, b| s.get(i) == Some(&b);
    if s.len() != 24
        || !delimiters(4, b'-')
        || !delimiters(7, b'-')
        || !delimiters(10, b'T')
        || !delimiters(13, b':')
        || !delimiters(16, b':')
        || !delimiters(19, b'.')
        || !delimiters(23, b'Z')
        || s.iter()
            .enumerate()
            .any(|(i, b)| !matches!(i, 4 | 7 | 10 | 13 | 16 | 19 | 23) && !b.is_ascii_digit())
    {
        return None;
    }
    let two = |i: usize| (s[i] - b'0') * 10 + (s[i + 1] - b'0');
    let year = u16::from(two(0)) * 100 + u16::from(two(2));
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days = match two(5) {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => 28 + u8::from(leap),
        _ => 0,
    };
    if year == 0 || !(1..=days).contains(&two(8)) || two(11) > 23 || two(14) > 59 || two(17) > 59 {
        return None;
    }
    Some(v.clone())
}

fn project_session(task: &Value, goal: Value) -> std::result::Result<Value, Fault> {
    let Some(title) = display(&task["title"], 100).filter(|s| !s.is_empty()) else {
        return Err(Fault::Unavailable);
    };
    let status = task["status"]
        .as_str()
        .filter(|s| matches!(*s, "completed" | "cancelled"))
        .ok_or(Fault::Unavailable)?;
    let id = task["id"].as_str().ok_or(Fault::Unavailable)?;
    if goal["work_id"] != id
        || task["completionKnown"] != (status == "completed")
        || !(task["state"].is_null() || task["state"] == "ended")
        || (status == "completed" && !task["cancelledAt"].is_null())
        || (status == "cancelled" && !task["completedAt"].is_null())
    {
        return Err(Fault::Unavailable);
    }
    let mut session = json!({"id":id,"taskId":id,"sessionId":id,"workspace":"","status":status,"title":title,
        "completionKnown":task["completionKnown"],"goalMode":goal});
    if task["state"] == "ended" {
        session["state"] = json!("ended");
    }
    for (key, max) in [
        ("objective", 500),
        ("summary", 2000),
        ("resultSummary", 2000),
        ("currentStage", 200),
        ("currentActivity", 500),
    ] {
        if let Some(text) = display(&task[key], max) {
            session[key] = json!(text);
        }
    }
    if let Some(code) = task["endReason"]
        .as_str()
        .filter(|s| matches!(*s, "explicit_completion" | "explicit_cancellation"))
    {
        session["endReason"] = json!(code);
    }
    if let Some(code) = task["validation"].as_str().filter(|s| {
        matches!(
            *s,
            "not_run" | "not_required" | "passed" | "failed" | "stale" | "not_configured"
        )
    }) {
        session["validation"] = json!(code);
    }
    for key in [
        "startedAt",
        "startedAtIso",
        "createdAt",
        "endedAt",
        "completedAt",
        "cancelledAt",
    ] {
        if let Some(v) = date(&task[key]) {
            session[key] = v;
        }
    }
    if !["startedAt", "startedAtIso", "createdAt"]
        .into_iter()
        .any(|k| session.get(k).is_some())
        || !["endedAt", "completedAt", "cancelledAt"]
            .into_iter()
            .any(|k| session.get(k).is_some())
    {
        return Err(Fault::Unavailable);
    }
    if task["durationMs"].as_u64().is_some_and(|n| n <= MAX_SAFE) {
        session["durationMs"] = task["durationMs"].clone();
    }
    for field in [
        "toolCallCount",
        "successfulToolCallCount",
        "failedToolCallCount",
    ] {
        // Existing renderer-facing History defaults these exactly as release.
        if task[field].as_f64() == Some(0.0) {
            session[field] = json!(0);
        }
    }
    let p = &task["progress"];
    if let Some(mode) = p["mode"]
        .as_str()
        .filter(|v| matches!(*v, "complete" | "determinate" | "indeterminate"))
    {
        let mut progress = json!({"mode":mode});
        for (field, max) in [
            ("percentage", 100),
            ("completedUnits", 50),
            ("totalUnits", 50),
        ] {
            if p[field].as_u64().is_some_and(|n| n <= max) {
                progress[field] = p[field].clone();
            }
        }
        if p["source"] == "task_plan" {
            progress["source"] = p["source"].clone();
        }
        if let Some(label) = display(&p["label"], 120) {
            progress["label"] = json!(label);
        }
        session["progress"] = progress;
    }
    let plan = &task["plan"];
    let steps = plan["steps"]
        .as_array()
        .filter(|v| (1..=50).contains(&v.len()))
        .ok_or(Fault::Unavailable)?;
    let revision = plan["revision"]
        .as_u64()
        .filter(|n| (1..=MAX_SAFE).contains(n))
        .ok_or(Fault::Unavailable)?;
    let mut selected = Vec::with_capacity(steps.len());
    let mut seen = HashSet::new();
    for step in steps {
        let id = step["id"]
            .as_str()
            .filter(|s| {
                (1..32).contains(&s.len())
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            })
            .ok_or(Fault::Unavailable)?;
        if !seen.insert(id) {
            return Err(Fault::Unavailable);
        }
        let status = step["status"]
            .as_str()
            .filter(|s| {
                matches!(
                    *s,
                    "pending" | "in_progress" | "completed" | "blocked" | "skipped"
                )
            })
            .ok_or(Fault::Unavailable)?;
        let title = display(&step["title"], 300)
            .filter(|s| !s.is_empty())
            .ok_or(Fault::Unavailable)?;
        let mut v = json!({"id":id,"status":status,"title":title});
        if let Some(detail) = display(&step["detail"], 500).filter(|s| !s.is_empty()) {
            v["detail"] = json!(detail);
        }
        selected.push(v);
    }
    session["plan"] = json!({"revision":revision,"steps":selected});
    let body = json!({"ok":true,"session":session});
    if serde_json::to_vec(&body)
        .map_err(|_| Fault::Unavailable)?
        .len()
        > 192 * 1024
    {
        return Err(Fault::Unavailable);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::DirBuilderExt, path::PathBuf};

    #[test]
    fn display_and_dates_reject_paths_opaque_tokens_and_invalid_time() {
        for text in [
            "C:\\Users\\secret",
            "task/file",
            "https://example.test",
            "file%2Fprivate",
            "private 0123456789abcdef0123456789abcdef",
        ] {
            assert!(display(&json!(text), 100).is_none());
        }
        for invalid in [
            json!("just text"),
            json!("2026-00-03T00:00:00.000Z"),
            json!("2026-02-29T00:00:00.000Z"),
            json!("2026-01-03T27:00:00.000Z"),
            json!(-1),
            json!("2026-01-03T00:00:00.000/"),
        ] {
            assert!(date(&invalid).is_none());
        }
        assert_eq!(
            date(&json!("2026-01-03T00:00:00.000Z")),
            Some(json!("2026-01-03T00:00:00.000Z"))
        );
        assert_eq!(
            display(&json!("Read this checklist"), 100).as_deref(),
            Some("Read this checklist")
        );
    }

    #[test]
    #[ignore = "requires explicit independent release snapshots from replay-dashboard-retained-goal.mjs"]
    fn exact_dashboard_goal_only_projection() {
        let root = PathBuf::from(std::env::var_os("RELAI_DASHBOARD_RETAINED_GOAL_REPLAY").unwrap());
        let source = root.join("closed");
        let file = source.join("durable-state.sqlite");
        let before = fs::read(&file).unwrap();
        let oracle: Value =
            serde_json::from_slice(&fs::read(root.join("adapter-oracle.json")).unwrap()).unwrap();
        let owner = oracle["owner"].as_str().unwrap();
        let id = |name| oracle["fixtures"][name].as_str().unwrap();
        let h = DashboardHistory::open_closed_state_dir(&source).unwrap();
        let mut views = json!({});
        for mode in ["stopped", "stoppedLoop"] {
            let task = id(mode);
            let h = h.grant_retained_goal(task, owner).unwrap();
            let query = format!("task={task}");
            let (status, body) = h.get(Some(&query)).unwrap();
            assert_eq!(status, 200);
            assert_eq!(body, oracle["expected"][mode], "{mode}");
            assert_eq!(h.get(Some(&format!("{query}&activityOnly=1"))), Some((200,
                json!({"ok":true,"goalMode":body["session"]["goalMode"],
                    "activity":{"entries":[],"page":{"hasMore":false,"nextCursor":null,"totalCount":0}}}))));
            assert_eq!(h.get(Some(&format!("{query}&trace=1"))).unwrap().0, 501);
            assert_eq!(h.get(Some(&format!("{query}&task={task}"))).unwrap().0, 400);
            assert_eq!(
                h.get(Some(&format!("{query}&owner=untrusted"))).unwrap().0,
                400
            );
            assert!(
                h.get(Some(&format!("task={}", id("foreignTask"))))
                    .is_none()
            );
            assert!(body.get("activity").is_none() && body.get("trace").is_none());
            assert!(body["session"].get("events").is_none());
            views[mode] = body;
        }
        fs::write(
            root.join("projector-view.json"),
            serde_json::to_vec(&views).unwrap(),
        )
        .unwrap();
        let task = id("cancelled");
        let selected = h.grant_retained_goal(task, owner).unwrap();
        let (status, body) = selected.get(Some(&format!("task={task}"))).unwrap();
        assert_eq!(status, 200);
        assert_eq!(body["session"]["status"], "cancelled");
        assert_eq!(body["session"]["goalMode"]["state"], "cancelled");
        assert_eq!(body["session"]["goalMode"]["modeAcknowledgement"]["readiness"], "cancelled");
        assert_eq!(body["session"]["goalMode"]["objectiveAchieved"], false);
        assert_eq!(body["session"]["plan"]["steps"][0]["status"], "pending");
        for rejected in [
            "foreignGoal",
            "foreignTask",
            "openLoop",
            "finished",
            "completed_unverified",
            "missing",
        ] {
            assert!(
                h.grant_retained_goal(id(rejected), owner).is_err(),
                "{rejected}"
            );
        }
        let task = id("stopped");
        let q = format!("task={task}");
        let scoped = h.grant_retained_goal(task, owner).unwrap();
        let audit = source.join("audit.jsonl.1");
        fs::write(&audit, b"{\"file\":\"private\"}\n").unwrap();
        assert_eq!(scoped.get(Some(&q)).unwrap().0, 503);
        assert!(h.grant_retained_goal(task, owner).is_err());
        fs::remove_file(&audit).unwrap();
        assert_eq!(scoped.get(Some(&q)).unwrap().0, 200);
        for (i,sql) in [
            "UPDATE task_history SET payload=json_set(payload,'$.events',json('[{}]')) WHERE id=?1",
            "INSERT INTO task_history_events VALUES(?1,'retained',0,1,'2026-01-03T00:00:00.000Z','',?1,'{}')",
            "UPDATE task_history SET payload=json_set(payload,'$.changedFiles',json('[\"private.txt\"]')) WHERE id=?1",
            "UPDATE task_history SET payload=json_set(payload,'$.changedFilesTruncated',json('true')) WHERE id=?1",
            "UPDATE task_history SET payload=json_set(payload,'$.toolCallCount',3) WHERE id=?1",
            "UPDATE task_history SET payload=json_set(payload,'$.plan.steps[0].title','/private/folder') WHERE id=?1",
            "UPDATE task_history SET payload=json_set(payload,'$.startedAt','n/a','$.createdAt','n/a','$.startedAtIso','n/a') WHERE id=?1",
            "UPDATE task_history SET payload=json_set(payload,'$.state','working') WHERE id=?1",
        ].into_iter().enumerate() {
            let folder=root.join(format!("refused-{i}"));
            fs::DirBuilder::new().mode(0o700).create(&folder).unwrap();
            let dirty=folder.join("durable-state.sqlite");
            fs::copy(&file,&dirty).unwrap();
            let db=Connection::open(&dirty).unwrap();
            assert_eq!(db.execute(sql,[task]).unwrap(),1);
            drop(db);
            let own_before=fs::read(&dirty).unwrap();
            let held=DashboardHistory::open_closed_state_dir(&folder).unwrap();
            assert!(held.grant_retained_goal(task,owner).is_err(),"{i}");
            assert_eq!(fs::read(&dirty).unwrap(),own_before);
        }
        assert_eq!(fs::read(&file).unwrap(), before);
        assert!(h.still_closed());
        let replacement = root.join("replacement");
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&replacement)
            .unwrap();
        let replacer = replacement.join("durable-state.sqlite");
        fs::copy(&file, &replacer).unwrap();
        let sealed = DashboardHistory::open_closed_state_dir(&replacement)
            .unwrap()
            .grant_retained_goal(task, owner)
            .unwrap();
        let older = root.join("replaced-closed");
        fs::rename(&replacement, &older).unwrap();
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&replacement)
            .unwrap();
        fs::copy(older.join("durable-state.sqlite"), &replacer).unwrap();
        assert_eq!(sealed.get(Some(&q)).unwrap().0, 503);
        assert_eq!(fs::read(file).unwrap(), before);
    }
}
