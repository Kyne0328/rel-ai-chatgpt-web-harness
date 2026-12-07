//! Receipt projection for an already-authorized Work history page.
//!
//! The host owns record selection, legacy field extraction, scoping, cursors,
//! and envelope budgeting. Only bounded display fields, expressed as original
//! UTF-16 code units, belong here. This crate cannot access application state.
#![forbid(unsafe_code)]

pub const MAX_ROWS: usize = 100;
pub const SHORT_UTF8_CAP: usize = 200;
pub const TASK_TITLE_UTF8_CAP: usize = 400;
pub const ACTIVITY_SUMMARY_UTF8_CAP: usize = 600;

/// Stock task receipt fields after host alias and String coercion. The host
/// separately attaches the same authorized workspace and per-row cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRow<T> {
    pub work_id: T,
    pub title: T,
    pub status: T,
    pub updated_at: T,
    pub started_at: T,
    pub ended_at: T,
}

/// Stock activity receipt fields after host alias and String coercion. Only
/// the tool display name and selected error code enter this projection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityRow<T> {
    pub event_id: T,
    pub operation_id: T,
    pub work_id: T,
    pub timestamp: T,
    pub tool: T,
    pub status: T,
    pub summary: T,
    pub error_code: T,
}

/// Each field must contain the complete original string or its first
/// `field_cap + 1` code units. A prefix of that length is always provably
/// over the UTF-8 budget, since UTF-8 uses at least one byte per code unit.
pub fn project_task(row: &TaskRow<&[u16]>) -> Option<TaskRow<Vec<u16>>> {
    Some(TaskRow {
        work_id: short(row.work_id)?,
        title: head(row.title, TASK_TITLE_UTF8_CAP)?,
        status: short(row.status)?,
        updated_at: short(row.updated_at)?,
        started_at: short(row.started_at)?,
        ended_at: short(row.ended_at)?,
    })
}

/// Input bounds follow the same complete-or-bounded-prefix rule as tasks.
pub fn project_activity(row: &ActivityRow<&[u16]>) -> Option<ActivityRow<Vec<u16>>> {
    Some(ActivityRow {
        event_id: short(row.event_id)?,
        operation_id: short(row.operation_id)?,
        work_id: short(row.work_id)?,
        timestamp: short(row.timestamp)?,
        tool: short(row.tool)?,
        status: short(row.status)?,
        summary: head(row.summary, ACTIVITY_SUMMARY_UTF8_CAP)?,
        error_code: short(row.error_code)?,
    })
}

/// Preserve source row count and order. A malformed page yields no receipt,
/// so callers cannot advance a cursor past an unreturned row.
pub fn project_tasks(page: &[TaskRow<&[u16]>]) -> Option<Vec<TaskRow<Vec<u16>>>> {
    (page.len() <= MAX_ROWS)
        .then(|| page.iter().map(project_task).collect())
        .flatten()
}

/// Preserve source row count and order, including empty display fields.
pub fn project_activities(page: &[ActivityRow<&[u16]>]) -> Option<Vec<ActivityRow<Vec<u16>>>> {
    (page.len() <= MAX_ROWS)
        .then(|| page.iter().map(project_activity).collect())
        .flatten()
}

fn short(source: &[u16]) -> Option<Vec<u16>> {
    head(source, SHORT_UTF8_CAP)
}

fn head(source: &[u16], cap: usize) -> Option<Vec<u16>> {
    if source.len() > cap + 1 {
        return None;
    }
    let scalars = || char::decode_utf16(source.iter().copied()).map(|c| c.unwrap_or('\u{fffd}'));
    // Stock returns the original JS string when it fits, including lone
    // surrogates and genuine trailing U+FFFD. A Rust String cannot represent it.
    if scalars().map(char::len_utf8).sum::<usize>() <= cap {
        return Some(source.to_vec());
    }
    // The UTF-8 byte prefix may end halfway through one scalar. Stock decodes
    // that tail as U+FFFD and removes trailing U+FFFD (even literal ones). It
    // is equivalent to collecting complete scalars that fit, then trimming.
    let mut units = Vec::with_capacity(source.len());
    let mut remaining = cap;
    let mut last_untrimmed = 0;
    for scalar in scalars() {
        let Some(after) = remaining.checked_sub(scalar.len_utf8()) else {
            break;
        };
        remaining = after;
        units.extend_from_slice(scalar.encode_utf16(&mut [0; 2]));
        if scalar != '\u{fffd}' {
            last_untrimmed = units.len();
        }
    }
    units.truncate(last_untrimmed);
    Some(units)
}

#[cfg(test)]
mod tests;
