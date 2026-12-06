//! Read-only view of quiet retained planning work in the admitted cold service.
//! This never observes live Work. Case admits the exact tagged successful
//! project Start+Plan recording family, not general nonterminal recovery.
use super::{
    INACCESSIBLE, Result, UNSUPPORTED, canonical_event, cold_overview, retained_activity_display,
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const IDLE_MS: i64 = 5 * 60 * 1000;
const MAX_EVENTS: i64 = 24;
const MAX_EMBEDDED_BYTES: usize = 256 * 1024;

pub(super) struct Projection {
    last: i64,
    inactive_at: String,
    resume: String,
    progress: Value,
    workspace: String,
    // Prepared display receipts only. Bind index lookups to identity and a
    // digest of the exact admitted embedded event; never retain raw event body.
    events: BTreeMap<String, ([u8; 32], Value)>,
    ordered: Vec<Value>,
}

fn blank(v: &Value) -> bool {
    v.is_null() || v == "" || v.as_array().is_some_and(Vec::is_empty)
}

fn zero(v: &Value) -> bool {
    v.is_null() || v.as_i64() == Some(0)
}

fn ordinary_resume(v: &Value, recorded: &str) -> Option<String> {
    if blank(v) {
        return Some(recorded.to_owned());
    }
    let mode = v.as_str()?;
    matches!(mode, "planning" | "running").then(|| mode.to_owned())
}

fn progress(v: &Value) -> Option<Value> {
    if v.is_null() {
        return Some(json!({"mode":"indeterminate","label":"Ready to resume"}));
    }
    let src = v.as_object()?;
    let mut out = match src.get("mode").and_then(Value::as_str)? {
        "indeterminate" | "complete" => json!({"mode":"indeterminate"}),
        "determinate" => {
            let done = src.get("completedUnits")?.as_u64()?;
            let all = src.get("totalUnits")?.as_u64()?;
            let percentage = src.get("percentage")?.as_u64()?;
            let source = src.get("source")?.as_str()?;
            if !(1..=200).contains(&all) || done > all || percentage > 100 || source != "task_plan"
            {
                return None;
            }
            let rounded = (200 * done + all) / (2 * all);
            json!({"mode":"determinate","completedUnits":done,"totalUnits":all,
                "percentage":rounded.min(percentage).min(99),"source":source})
        }
        _ => return None,
    };
    if let Some(label) = src.get("label") {
        let label = label.as_str()?;
        if label.chars().count() > 120
            || label.trim() != label
            || label.chars().any(char::is_control)
        {
            return None;
        }
        if !label.is_empty() {
            out["label"] = json!(super::sanitize(label, 120));
        }
    }
    Some(out)
}

fn digest(v: &Value) -> Result<[u8; 32]> {
    Ok(Sha256::digest(serde_json::to_vec(v).map_err(|_| UNSUPPORTED)?).into())
}

impl Projection {
    pub(super) fn admit(
        read: &Connection,
        raw: &str,
        id: &str,
        expected_workspace: Option<&str>,
        known_count: Option<i64>,
        now: i64,
    ) -> Result<Self> {
        if raw.len() > MAX_EMBEDDED_BYTES || id.is_empty() || id.len() > 256 {
            return Err(UNSUPPORTED);
        }
        let row = super::object(raw).ok_or(UNSUPPORTED)?;
        let workspace = row["workspace"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control))
            .ok_or(UNSUPPORTED)?;
        let mode = row["status"].as_str().ok_or(UNSUPPORTED)?;
        if row["version"].as_u64() != Some(3)
            || ["id", "taskId", "sessionId"].iter().any(|k| row[*k] != id)
            || expected_workspace.is_some_and(|s| s != workspace)
            || !matches!(
                (mode, row["state"].as_str()),
                ("planning", Some("waiting")) | ("running", Some("working"))
            )
            || (!blank(&row["mode"]) && row["mode"] != "normal")
            || row["activeCalls"].as_i64() != Some(0)
            || !row["currentOperations"]
                .as_array()
                .is_some_and(Vec::is_empty)
            || row["completionKnown"] != false
            || (!row["terminal"].is_null() && row["terminal"] != false)
            || [
                "endedAt",
                "completedAt",
                "cancelledAt",
                "endReason",
                "terminalReason",
                "completionSource",
                "cancellationInitiator",
                "errorSummary",
                "commitHead",
                "commitHeads",
                "changedFiles",
                "backgroundOperation",
                "backgroundOperations",
            ]
            .iter()
            .any(|k| !blank(&row[*k]))
            || ["changedFileCount", "failedToolCallCount", "failures"]
                .iter()
                .any(|k| !zero(&row[*k]))
            || (!row["changedFilesTruncated"].is_null() && row["changedFilesTruncated"] != false)
            || !cold_overview::no_inline_goal(&row)
        {
            return Err(UNSUPPORTED);
        }
        let no_goal: bool = read
            .query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM state_meta WHERE key IN (?1,?2))",
                params![
                    format!("chatgpt_goal:{id}"),
                    format!("chatgpt_goal_link:{id}")
                ],
                |r| r.get(0),
            )
            .map_err(|_| INACCESSIBLE)?;
        if !no_goal {
            return Err(UNSUPPORTED);
        }
        let embedded = row["events"].as_array().ok_or(UNSUPPORTED)?;
        // Need a full, bounded, started+planned receipt sequence, not the
        // summary table's lone-event shortcut or a partial old-format history.
        if !(2..=MAX_EVENTS as usize).contains(&embedded.len())
            || known_count.is_some_and(|n| n != embedded.len() as i64)
        {
            return Err(UNSUPPORTED);
        }
        let mut last = 0;
        for k in ["lastActivityAt", "updatedAt", "endedAt", "completedAt"] {
            last = last.max(cold_overview::utc_ms(read, &row[k]).ok_or(UNSUPPORTED)?);
        }
        let mut events = BTreeMap::new();
        let mut ordered = Vec::with_capacity(embedded.len());
        let mut sequence = 0;
        for (position, event) in embedded.iter().enumerate() {
            let newseq = event["sequence"]
                .as_u64()
                .filter(|n| *n > sequence)
                .ok_or(UNSUPPORTED)?;
            sequence = newseq;
            if !canonical_event(event, id)
                || event["workspace"] != workspace
                || event["action"]
                    != if position == 0 {
                        "work.begin"
                    } else {
                        "work.plan"
                    }
            {
                return Err(UNSUPPORTED);
            }
            for k in ["completedAt", "timestamp", "ts", "startedAt"] {
                last = last.max(cold_overview::utc_ms(read, &event[k]).ok_or(UNSUPPORTED)?);
            }
            let key = event["eventId"].as_str().ok_or(UNSUPPORTED)?;
            let prepared = retained_activity_display::clean_interrupted_observation(event.clone())?;
            if events
                .insert(key.to_owned(), (digest(event)?, prepared.clone()))
                .is_some()
            {
                return Err(UNSUPPORTED);
            }
            ordered.push(prepared);
        }
        let inactive = last
            .checked_add(IDLE_MS)
            .filter(|when| *when <= now && last > 0)
            .ok_or(UNSUPPORTED)?;
        let inactive_at: String = read
            .query_row(
                "SELECT strftime('%Y-%m-%dT%H:%M:%fZ',?1/1000.0,'unixepoch')",
                [inactive],
                |r| r.get(0),
            )
            .map_err(|_| INACCESSIBLE)?;
        // Validate *all* exact selected index records before publishing any
        // view or page, including records beyond this HTTP cursor.
        let mut verify=read.prepare(
            "SELECT workspace,session_id,CASE WHEN length(CAST(payload AS BLOB))<=65536 THEN payload END
               FROM task_history_events WHERE task_id=?1 LIMIT ?2",
        ).map_err(|_| INACCESSIBLE)?;
        let mut rows = verify
            .query(params![id, MAX_EVENTS + 1])
            .map_err(|_| INACCESSIBLE)?;
        let mut seen = std::collections::BTreeSet::new();
        while let Some(indexed) = rows.next().map_err(|_| INACCESSIBLE)? {
            let indexed_workspace: String = indexed.get(0).map_err(|_| INACCESSIBLE)?;
            let indexed_session: String = indexed.get(1).map_err(|_| INACCESSIBLE)?;
            let indexed_payload: Option<String> = indexed.get(2).map_err(|_| INACCESSIBLE)?;
            let indexed_payload =
                super::object(indexed_payload.as_deref().ok_or(UNSUPPORTED)?).ok_or(UNSUPPORTED)?;
            let key = indexed_payload["eventId"].as_str().ok_or(UNSUPPORTED)?;
            let (expected, _) = events.get(key).ok_or(UNSUPPORTED)?;
            if indexed_workspace != workspace
                || indexed_session != id
                || expected != &digest(&indexed_payload)?
                || !seen.insert(key.to_owned())
            {
                return Err(UNSUPPORTED);
            }
        }
        if seen.len() != events.len() {
            return Err(UNSUPPORTED);
        }
        Ok(Self {
            last,
            inactive_at,
            resume: ordinary_resume(&row["resumeStatus"], mode).ok_or(UNSUPPORTED)?,
            progress: progress(&row["progress"]).ok_or(UNSUPPORTED)?,
            workspace: workspace.to_owned(),
            events,
            ordered,
        })
    }

    pub(super) fn indexed(&self, event: &Value) -> Result<Value> {
        let key = event["eventId"].as_str().ok_or(UNSUPPORTED)?;
        let (base, public) = self.events.get(key).ok_or(UNSUPPORTED)?;
        if base != &digest(event)? {
            return Err(UNSUPPORTED);
        }
        Ok(public.clone())
    }

    pub(super) fn workspace(&self) -> &str {
        &self.workspace
    }

    pub(super) fn apply(&self, record: &mut Value, with_embedded: bool) {
        for (key, value) in [
            ("state", json!("inactive")),
            ("status", json!("inactive")),
            ("resumeStatus", json!(self.resume)),
            ("progress", self.progress.clone()),
            ("currentStage", json!("Inactive")),
            ("completionKnown", json!(false)),
            ("endReason", json!("")),
            ("terminalReason", json!("")),
            ("activeCalls", json!(0)),
            ("currentOperations", json!([])),
            ("updatedAt", json!(self.inactive_at)),
            ("inactiveAt", json!(self.inactive_at)),
            ("lastActivityAt", json!(self.last)),
            ("endedAt", Value::Null),
            ("completedAt", Value::Null),
            ("cancelledAt", Value::Null),
        ] {
            record[key] = value;
        }
        if with_embedded {
            record["events"] = json!(self.ordered);
        }
    }
}
