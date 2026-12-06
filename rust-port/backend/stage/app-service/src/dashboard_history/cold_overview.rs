//! A conservative subset of tagged 1.3.0 isStoredSessionNoise, limited to
//! the already admitted immutable overview. These are older flat recordings,
//! not today's structured tracker events. Unknown evidence is not hidden.
use rusqlite::Connection;
use serde_json::Value;

const STALE_MS: i64 = 8 * 60 * 60 * 1000;

fn empty(v: &Value) -> bool {
    v.is_null() || v == "" || v.as_array().is_some_and(Vec::is_empty)
}

fn zero(v: &Value) -> bool {
    v.is_null() || v.as_i64() == Some(0)
}

pub(super) fn no_inline_goal(v: &Value) -> bool {
    match v {
        Value::Object(m) => m.iter().all(|(k, v)| {
            (!k.to_ascii_lowercase().contains("goal") || empty(v)) && no_inline_goal(v)
        }),
        Value::Array(a) => a.iter().all(no_inline_goal),
        _ => true,
    }
}

pub(super) fn utc_ms(db: &Connection, v: &Value) -> Option<i64> {
    if v.is_null() || v == "" {
        return Some(0);
    }
    if let Some(n) = v.as_i64() {
        return (n >= 0).then_some(n);
    }
    let s = v.as_str()?;
    if s.len() != 24 || !s.is_ascii() {
        return None;
    }
    db.query_row(
        "SELECT CAST(round(unixepoch(?1,'subsec')*1000) AS INTEGER)
         WHERE strftime('%Y-%m-%dT%H:%M:%fZ',unixepoch(?1,'subsec'),'unixepoch')=?1",
        [s],
        |row| row.get(0),
    )
    .ok()
}

pub(super) fn retired_begin_only(
    read: &Connection,
    raw: &str,
    id: &str,
    count: i64,
    now: i64,
) -> bool {
    let classify = || -> Option<()> {
        let cutoff = now.checked_sub(STALE_MS)?;
        if count != 1 || id.is_empty() || id.len() > 256 {
            return None;
        }
        // Reuse the exact released History projection (including validation of
        // the embedded event) before considering omission. Normal summary mode
        // strips events, so proving this from its sanitized value alone is unsafe.
        let checked = super::checked_record(raw, id, true).ok()??;
        let row = super::object(raw)?;
        if checked["status"] != "planning"
            || row["status"] != "planning"
            || row["state"] != "waiting"
            || (!empty(&row["mode"]) && row["mode"] != "normal")
            || ["completionKnown", "terminal"]
                .iter()
                .any(|k| !row[*k].is_null() && row[*k] != false)
            || ["activeCalls", "changedFileCount"]
                .iter()
                .any(|k| !zero(&row[*k]))
            || [
                "changedFiles",
                "currentOperations",
                "commitHead",
                "commitHeads",
                "completedAt",
                "endedAt",
                "cancelledAt",
                "endReason",
                "terminalReason",
                "cancellationInitiator",
                "completionSource",
            ]
            .iter()
            .any(|k| !empty(&row[*k]))
            || (!row["changedFilesTruncated"].is_null() && row["changedFilesTruncated"] != false)
            || !no_inline_goal(&row)
        {
            return None;
        }
        let [event] = checked["events"].as_array()?.as_slice() else {
            return None;
        };
        if row["events"].as_array()?.len() != 1
            || !super::canonical_event(event, id)
            || event["tool"] != "work.begin"
            || event["category"] != "tool"
            || event["action"] != "work.begin"
            || event["status"] != "succeeded"
            || event["ok"] != true
            || !empty(&event["error"])
        {
            return None;
        }
        // Consult only existence for two fixed tagged per-task keys in the
        // same read transaction as the summary, even when no Goal was selected.
        // Do not read a marker value, choose a different source, or use a prefix scan.
        let no_separate_goal: bool = read
            .query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM state_meta WHERE key IN (?1,?2))",
                rusqlite::params![
                    format!("chatgpt_goal:{id}"),
                    format!("chatgpt_goal_link:{id}")
                ],
                |row| row.get(0),
            )
            .ok()?;
        if !no_separate_goal {
            return None;
        }
        let mut last = 0;
        for (subject, keys) in [
            (
                &row,
                &["lastActivityAt", "updatedAt", "endedAt", "completedAt"][..],
            ),
            (event, &["completedAt", "timestamp", "ts", "startedAt"][..]),
        ] {
            for k in keys {
                last = last.max(utc_ms(read, &subject[*k])?);
            }
        }
        (last > 0 && last <= cutoff).then_some(())
    };
    classify().is_some()
}
