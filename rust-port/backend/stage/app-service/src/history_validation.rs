//! Read an already recorded validation badge from one owned closed history fixture.
//! It never infers fresh validation, consults project files, or runs checks.
use crate::{history_events::HistoryReader, history_session::preflight};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rusqlite::{OptionalExtension, Row, params, types::ValueRef};
use serde_json::{Value, json};
use std::{fs, os::unix::fs::MetadataExt, path::Path};

pub type Fault = &'static str;
type Result<T> = std::result::Result<T, Fault>;
const BAD_REQUEST: Fault = "invalid_history_validation_request";
const BAD_FILE: Fault = "closed_history_snapshot_required";
const UNCHANGED_REQUIRED: Fault = "history_snapshot_changed";
const READ_FAILED: Fault = "history_validation_read_failed";

struct Selection<'a> {
    workspace: &'a str,
    principal: &'a str,
    task: &'a str,
}
impl<'a> Selection<'a> {
    fn parse(request: &'a Value) -> Result<Self> {
        let object = request.as_object().ok_or(BAD_REQUEST)?;
        if object.len() != 3
            || !object.keys().all(|key| {
                matches!(
                    key.as_str(),
                    "workspace" | "principalFingerprint" | "taskId"
                )
            })
        {
            return Err(BAD_REQUEST);
        }
        fn id<'a>(v: &'a Value, max: usize, punctuation: &[u8]) -> Result<&'a str> {
            v.as_str()
                .filter(|text| {
                    (1..=max).contains(&text.len())
                        && text
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || punctuation.contains(&b))
                })
                .ok_or(BAD_REQUEST)
        }
        let principal = request["principalFingerprint"]
            .as_str()
            .filter(|value| {
                value.len() == 43
                    && URL_SAFE_NO_PAD
                        .decode(value)
                        .is_ok_and(|bytes| bytes.len() == 32)
            })
            .ok_or(BAD_REQUEST)?;
        Ok(Self {
            workspace: id(&request["workspace"], 80, b"._-")?,
            principal,
            task: id(&request["taskId"], 200, b"._:-")?,
        })
    }
}

#[derive(PartialEq, Eq)]
struct FileStamp {
    identity: (u64, u64, u32, u32, u64, u64),
    times: (i64, i64, i64, i64),
}
impl FileStamp {
    fn of(path: &Path) -> Result<Self> {
        let m = fs::symlink_metadata(path).map_err(|_| BAD_FILE)?;
        if !m.is_file() {
            return Err(BAD_FILE);
        }
        Ok(Self {
            identity: (m.dev(), m.ino(), m.uid(), m.mode(), m.nlink(), m.len()),
            times: (m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec()),
        })
    }
}

#[derive(Clone, Copy)]
enum Badge {
    Stale,
    Cancelled,
    NotRequired,
    Failed,
    Passed,
    NotRun,
    Unavailable,
    NotRecorded,
}
impl Badge {
    // First nonempty field has priority. Once chosen, malformed/unsupported
    // text is not silently replaced by a lower-priority, possibly stale pass.
    fn from_scalar(value: ValueRef<'_>) -> std::result::Result<Option<Self>, ()> {
        Ok(Some(match value {
            ValueRef::Null | ValueRef::Text(b"") => return Ok(None),
            ValueRef::Text(b"stale") => Self::Stale,
            ValueRef::Text(b"cancelled") => Self::Cancelled,
            ValueRef::Text(b"not_required") => Self::NotRequired,
            ValueRef::Text(b"failed") => Self::Failed,
            ValueRef::Text(b"passed") => Self::Passed,
            ValueRef::Text(b"not_run") => Self::NotRun,
            ValueRef::Text(b"unavailable") => Self::Unavailable,
            _ => return Err(()),
        }))
    }

    fn for_row(row: &Row<'_>) -> rusqlite::Result<Option<Self>> {
        let coarse_failure: bool = row.get(0)?;
        for idx in 1..=3 {
            match Self::from_scalar(row.get_ref(idx)?) {
                Ok(Some(Self::Stale)) => return Ok(Some(Self::Stale)),
                Ok(Some(Self::Cancelled)) => return Ok(Some(Self::Cancelled)),
                Ok(Some(Self::NotRequired)) => return Ok(Some(Self::NotRequired)),
                Ok(Some(value)) => {
                    return Ok(Some(if coarse_failure { Self::Failed } else { value }));
                }
                Ok(None) => (),
                Err(()) => return Ok(None),
            }
        }
        Ok(Some(if coarse_failure {
            Self::Failed
        } else {
            Self::NotRecorded
        }))
    }

    fn dto(self) -> Value {
        let (status, label, tone) = match self {
            Self::Stale => ("stale", "Out of date; recheck", "warn"),
            Self::Cancelled => ("cancelled", "Cancelled", "neutral"),
            Self::NotRequired => ("not_required", "Not required", "neutral"),
            Self::Failed => ("failed", "Failed", "bad"),
            Self::Passed => ("passed", "Passed", "good"),
            Self::NotRun => ("not_run", "Not run", "neutral"),
            Self::Unavailable => ("unavailable", "Unavailable", "neutral"),
            Self::NotRecorded => ("not_recorded", "Not recorded", "neutral"),
        };
        json!({"status":status,"label":label,"tone":tone})
    }
}

fn selected(reader: &HistoryReader, scope: Selection<'_>) -> Result<Option<Badge>> {
    let read = reader.0.unchecked_transaction().map_err(|_| READ_FAILED)?;
    // Only return bounded scalar fields. Unknown types become a fixed non-text
    // sentinel, not a materialized plan object, command, event or raw record.
    read.query_row(
        "SELECT s.status='validation_failed',
            CASE coalesce(json_type(h.payload,'$.validation'),'null')
                WHEN 'text' THEN CASE WHEN length(CAST(json_extract(h.payload,'$.validation') AS BLOB))<=32
                    THEN json_extract(h.payload,'$.validation') ELSE 1 END
                WHEN 'null' THEN NULL ELSE 1 END,
            CASE coalesce(json_type(h.payload,'$.validationPlan.status'),'null')
                WHEN 'text' THEN CASE WHEN length(CAST(json_extract(h.payload,'$.validationPlan.status') AS BLOB))<=32
                    THEN json_extract(h.payload,'$.validationPlan.status') ELSE 1 END
                WHEN 'null' THEN NULL ELSE 1 END,
            CASE coalesce(json_type(h.payload,'$.validationStatus'),'null')
                WHEN 'text' THEN CASE WHEN length(CAST(json_extract(h.payload,'$.validationStatus') AS BLOB))<=32
                    THEN json_extract(h.payload,'$.validationStatus') ELSE 1 END
                WHEN 'null' THEN NULL ELSE 1 END
         FROM task_history_summaries s JOIN task_history h ON h.id=s.id
         WHERE s.id=?1 AND s.workspace=?2
            AND (CASE WHEN json_valid(s.payload) THEN json_extract(s.payload,'$.principalFingerprint') END)=?3
            AND (CASE WHEN length(CAST(h.payload AS BLOB))<=1048576 AND json_valid(h.payload)
                      THEN json_extract(h.payload,'$.principalFingerprint')=?3
                       AND json_extract(h.payload,'$.workspace')=?2
                       AND json_extract(h.payload,'$.version') IN (3,'3')
                       AND json_extract(h.payload,'$.id')=?1
                       AND json_extract(h.payload,'$.taskId')=?1
                       AND json_extract(h.payload,'$.sessionId')=?1
                       AND json_extract(h.payload,'$.status')=s.status
                       AND s.status IN ('completed','failed','cancelled','inactive',
                                        'validation_failed','blocked','waiting_for_approval')
                       AND (s.status='inactive'
                            OR coalesce(json_extract(h.payload,'$.endReason'),'')<>'inactivity_window')
                      END)=1",
        params![scope.task, scope.workspace, scope.principal],
        Badge::for_row,
    )
    .optional()
    .map(Option::flatten)
    .map_err(|_| READ_FAILED)
}

/// Reuse the known closed-snapshot and owner boundary. A fingerprint is a
/// caller-derived selection filter, not a credential or trust grant.
pub fn preview(root: &Path, request: &Value) -> Result<Value> {
    let scope = Selection::parse(request)?;
    let path = root.join("source.sqlite");
    let first = FileStamp::of(&path)?;
    if preflight::preflight(root).map_err(|_| BAD_FILE)?["historyReadable"] != true {
        return Err(BAD_FILE);
    }
    let reader = HistoryReader::open_snapshot(&path).map_err(|_| BAD_FILE)?;
    let result = selected(&reader, scope);
    if FileStamp::of(&path)? != first {
        return Err(UNCHANGED_REQUIRED);
    }
    Ok(match result? {
        Some(recorded) => json!({
            "contractVersion":1,"fixtureOnly":true,"readOnly":true,"found":true,
            "freshnessVerified":false,"recordedValidation":recorded.dto(),
        }),
        None => json!({
            "contractVersion":1,"fixtureOnly":true,"readOnly":true,
            "found":false,"reason":"session_unavailable",
        }),
    })
}
