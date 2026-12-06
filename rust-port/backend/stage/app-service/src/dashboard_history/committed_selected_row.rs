//! Fixed-row admission only: no repository reads, authorization
//! route, body rendering, state migration/write or delegation capability.
//! A product caller must verify a complete closed DashboardHistory seal before
//! and after a single read transaction and bind selection to the same owner.
use rusqlite::{Connection, OptionalExtension, params};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct RetainedRow {
    pub status: String,
}

pub(super) fn verified_candidate(
    db: &Connection,
    task: &str,
    workspace: &str,
    principal: &str,
    literal_path: &str,
    second: Option<&str>,
    commit: &str,
) -> rusqlite::Result<Option<RetainedRow>> {
    // Bind user/owner-chosen inputs before SQL; never derive a new grant from
    // stored labels. Caller already owns an allowed literal repository path.
    let ordinary_shape = |path: &str| {
        !path.is_empty()
            && path.len() <= 240
            && !path.contains(['\\', ':', '\0'])
            && !path.chars().any(char::is_control)
            && !path.split('/').any(|x| {
                x.trim() != x || matches!(x, "" | "." | "..") || x.eq_ignore_ascii_case(".git")
            })
    };
    if task.is_empty()
        || task.len() > 160
        || !task
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        || workspace.trim() != workspace
        || workspace.is_empty()
        || workspace.len() > 128
        || matches!(workspace, "." | "..")
        || !workspace
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" .-_".contains(&b))
        || principal.len() != 43
        || !principal
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        || !b"AEIMQUYcgkosw048".contains(&principal.as_bytes()[42])
        || !ordinary_shape(literal_path)
        || second
            .is_some_and(|path| !ordinary_shape(path) || literal_path.eq_ignore_ascii_case(path))
        || commit.len() != 40
        || !commit
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || commit.bytes().all(|b| b == b'0')
    {
        return Ok(None);
    }

    db.query_row(
        "WITH bounded(payload) AS MATERIALIZED (
           SELECT payload FROM task_history
           WHERE id=?1 AND typeof(payload)='text'
             AND length(CAST(payload AS BLOB))<=1048576
             AND (SELECT value FROM state_meta WHERE key='task_integrity_legacy_migrated_v1')='1'
             AND NOT EXISTS (SELECT 1 FROM task_integrity_tasks WHERE task_id=?1)
         ), structurally_sound(payload) AS MATERIALIZED (
           SELECT payload FROM bounded
           WHERE CASE WHEN json_valid(payload)=1 THEN
             json_type(payload)='object'
             AND (SELECT count(*) FROM json_each(payload)) =
                 (SELECT count(DISTINCT key COLLATE BINARY) FROM json_each(payload))
           ELSE 0 END
         )
         SELECT json_extract(payload,'$.status')
         FROM structurally_sound
         WHERE json_type(payload,'$.version')='integer' AND json_extract(payload,'$.version')=3
           AND json_extract(payload,'$.id')=?1
           AND json_extract(payload,'$.taskId')=?1
           AND json_extract(payload,'$.sessionId')=?1
           AND json_extract(payload,'$.workspace')=?2
           AND json_extract(payload,'$.principalFingerprint')=?3
           AND json_extract(payload,'$.status') IN ('completed','failed','cancelled')
           AND json_type(payload,'$.changedFiles')='array'
           AND json_array_length(payload,'$.changedFiles')=CASE WHEN ?6 IS NULL THEN 1 ELSE 2 END
           AND json_type(payload,'$.changedFiles[0]')='text'
           AND json_extract(payload,'$.changedFiles[0]')=?4
           AND (?6 IS NULL OR (json_type(payload,'$.changedFiles[1]')='text'
                AND json_extract(payload,'$.changedFiles[1]')=?6))
           AND coalesce(json_type(payload,'$.changedFilesTruncated'),'missing') IN ('false','missing')
           AND json_type(payload,'$.commitHead')='text' AND json_extract(payload,'$.commitHead')=?5
           AND json_type(payload,'$.commitHeads')='array'
           AND json_array_length(payload,'$.commitHeads')=1
           AND json_type(payload,'$.commitHeads[0]')='text'
           AND json_extract(payload,'$.commitHeads[0]')=?5",
        params![task,workspace,principal,literal_path,commit,second],
        |r| Ok(RetainedRow {status:r.get(0)?})
    ).optional()
}
