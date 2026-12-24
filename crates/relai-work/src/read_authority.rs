//! Ownership admission against the ordinary Work writer's sealed live SQLite rows.
//! A transport supplies the authenticated principal; the request may only
//! select a Work ID. This module never opens a pathname, creates a grant,
//! updates a Work row, or treats an unsealed legacy row as current authority.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
pub use rusqlite::Connection;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

#[cfg(target_os = "linux")]
mod live;
#[cfg(target_os = "linux")]
pub use live::LiveReadHistory;
#[cfg(windows)]
pub(crate) mod live_windows;
#[cfg(windows)]
pub use live_windows::{
    WindowsLeasedWorkRead, WindowsLiveWorkHistory, with_windows_leased_work_read,
    with_windows_live_work_history,
};


pub const SETTLEMENT_KEY: &str = "task_history_read_settlement_v1";
pub const CLEAR_REVISION_KEY: &str = "task_history_clear_revision_v1";
pub const SEAL_PREFIX: &str = "task_history_read_authority_v1:";
pub const PENDING_PREFIX: &str = "task_history_read_pending_v1:";
const MAX_CURRENT_ROW: i64 = 16 * 1024 * 1024;
const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadKind {
    Ordinary,
    RetainedOutput,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadWorkError {
    UnknownWork,
    HistoryUnavailable,
    WorkspaceMismatch,
    InvalidTaskState,
    WorkspaceBindingRequired,
}

impl ReadWorkError {
    pub fn code(self) -> &'static str {
        match self {
            Self::UnknownWork => "TASK_NOT_FOUND",
            Self::HistoryUnavailable => "TASK_HISTORY_UNAVAILABLE",
            Self::WorkspaceMismatch => "TASK_OWNERSHIP_MISMATCH",
            Self::InvalidTaskState => "INVALID_TASK_STATE",
            Self::WorkspaceBindingRequired => "WORKSPACE_BINDING_REQUIRED",
        }
    }
}

impl From<rusqlite::Error> for ReadWorkError {
    fn from(_: rusqlite::Error) -> Self {
        Self::HistoryUnavailable
    }
}

/// In-process admission only. Never serialize authority, fingerprints,
/// revision numbers, or digest data into the MCP result.
pub struct AuthorizedWorkRead {
    work_id: String,
    workspace: String,
    kind: ReadKind,
    terminal: bool,
    clear_revision: u64,
    plan: Option<Value>,
}

impl AuthorizedWorkRead {
    pub fn work_id(&self) -> &str {
        &self.work_id
    }
    pub fn workspace(&self) -> &str {
        &self.workspace
    }
    pub fn kind(&self) -> ReadKind {
        self.kind
    }
    pub fn is_terminal(&self) -> bool {
        self.terminal
    }
    pub fn clear_revision(&self) -> u64 {
        self.clear_revision
    }
    pub fn plan(&self) -> Option<&Value> {
        self.plan.as_ref()
    }
}

/// Select the already-bound workspace, or explicitly preflight binding a
/// projectless Work to a current, Rust-resolved and authorized workspace.
/// No variant selects a filesystem path or modifies the Work row.
#[derive(Clone, Copy)]
pub enum ActiveWorkPolicy<'a> {
    Bound {
        selected_workspace: Option<&'a str>,
    },
    FirstBind {
        selected_workspace: &'a str,
    },
    /// The action has separately admitted a non-Workspace operation. Keep
    /// the Work projectless; this never authorizes a synthetic alias.
    Unbound,
}

struct VerifiedWorkRow {
    work_id: String,
    principal_fingerprint: String,
    workspace: String,
    previous_workspace: Option<String>,
    terminal: bool,
    updated_at_ms: u64,
    clear_revision: u64,
    payload_sha256: String,
    plan: Option<Value>,
}

/// In-process active Work ownership/compare-and-set evidence, not a file
/// or artifact grant. Never serialize this as a public MCP response.
pub struct ActiveWorkOwner(VerifiedWorkRow);

impl ActiveWorkOwner {
    pub fn work_id(&self) -> &str {
        &self.0.work_id
    }

    pub fn principal_fingerprint(&self) -> &str {
        &self.0.principal_fingerprint
    }

    pub fn workspace(&self) -> &str {
        &self.0.workspace
    }

    pub fn previous_workspace(&self) -> Option<&str> {
        self.0.previous_workspace.as_deref()
    }

    pub fn updated_at_ms(&self) -> u64 {
        self.0.updated_at_ms
    }

    pub fn clear_revision(&self) -> u64 {
        self.0.clear_revision
    }

    pub fn payload_sha256(&self) -> &str {
        &self.0.payload_sha256
    }

    /// The already-verified Work plan; callers still apply their own
    /// operation-specific restrictions on selecting or advancing steps.
    pub fn plan(&self) -> Option<&Value> {
        self.0.plan.as_ref()
    }
}

fn id_valid(work_id: &str) -> bool {
    (1..=200).contains(&work_id.encode_utf16().count())
        && work_id.chars().all(|c| c > '\u{1f}' && c != '\u{7f}')
}

/// Check the canonical digest spelling emitted by the existing typed principal owner.
pub fn fingerprint_valid(fingerprint: &str) -> bool {
    fingerprint.len() == 43
        && URL_SAFE_NO_PAD
            .decode(fingerprint)
            .is_ok_and(|bytes| bytes.len() == 32 && URL_SAFE_NO_PAD.encode(bytes) == fingerprint)
}

fn same_owner(row: &Value, fingerprint: &str) -> bool {
    row["principalFingerprint"]
        .as_str()
        .is_some_and(|found| bool::from(found.as_bytes().ct_eq(fingerprint.as_bytes())))
}

fn exact_id(row: &Value, id: &str) -> bool {
    row["version"] == 3
        && ["id", "taskId", "sessionId"]
            .iter()
            .all(|key| row[*key] == id)
}

/// Admit a file or retained-output Read without changing its existing
/// bound-workspace and terminal-state rules.
pub fn admit_read_work(
    db: &mut Connection,
    work_id: &str,
    principal: &str,
    selected_alias: Option<&str>,
    kind: ReadKind,
) -> Result<AuthorizedWorkRead, ReadWorkError> {
    let current = verify_work_row(
        db,
        work_id,
        principal,
        ActiveWorkPolicy::Bound {
            selected_workspace: selected_alias,
        },
        kind == ReadKind::RetainedOutput,
        |_, _| {},
    )?;
    Ok(authorized_read(current, kind))
}

fn authorized_read(current: VerifiedWorkRow, kind: ReadKind) -> AuthorizedWorkRead {
    AuthorizedWorkRead {
        work_id: current.work_id,
        workspace: current.workspace,
        kind,
        terminal: current.terminal,
        clear_revision: current.clear_revision,
        plan: current.plan,
    }
}

/// Read the existing stock session policy in the same pinned transaction
/// that admits an already bound Work. It can inform the default text budget
/// only; it does not establish Work, principal, workspace or file authority.
#[cfg(target_os = "linux")]
pub fn admit_read_work_with_current_session(
    db: &mut Connection,
    work_id: &str,
    principal: &str,
    selected_alias: &str,
) -> Result<(AuthorizedWorkRead, bool), ReadWorkError> {
    let mut active = false;
    let current = verify_work_row(
        db,
        work_id,
        principal,
        ActiveWorkPolicy::Bound { selected_workspace: Some(selected_alias) },
        false,
        |snapshot, work| active = current_session_policy(snapshot, work),
    )?;
    Ok((authorized_read(current, ReadKind::Ordinary), active))
}

#[cfg(target_os = "linux")]
fn current_session_policy(snapshot: &Connection, work: &VerifiedWorkRow) -> bool {
    use relai_config_domain::{epoch_millis, iso_from_epoch_millis};

    // Mirrors the stock session policy idle TTL. Read only the safe shape
    // predicates and canonical timestamp, never the baseline paths or hint.
    const SESSION_IDLE_MS: u64 = 8 * 60 * 60 * 1000;
    let row = snapshot.query_row(
        "SELECT updated_at_ms,
            CASE WHEN json_valid(payload)
                AND json_type(payload, '$.updatedAt') = 'text'
                AND length(json_extract(payload, '$.updatedAt')) = 24
                AND json_type(payload, '$.baselineCaptured') IN ('true', 'false')
                AND json_extract(payload, '$.workspace') = ?1
                AND json_extract(payload, '$.taskId') = ?2
            THEN json_extract(payload, '$.updatedAt') END
         FROM session_policies
         WHERE workspace = ?1 AND task_id = ?2
           AND length(CAST(payload AS BLOB)) BETWEEN 1 AND ?3
           AND EXISTS (SELECT 1 FROM sqlite_schema
                       WHERE name = 'session_policies' AND type = 'table')
           AND EXISTS (SELECT 1 FROM state_meta
                       WHERE key = 'session_policies_legacy_migrated_v1' AND value = '1')",
        params![work.workspace, work.work_id, MAX_CURRENT_ROW],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?)),
    );
    let Ok((stamp @ 1..=MAX_SAFE_INTEGER, Some(timestamp))) = row else {
        // An absent, unreadable or unproven session never increases a budget.
        return false;
    };
    let stamp = stamp as u64;
    epoch_millis()
        .ok()
        .and_then(|now| now.checked_sub(stamp))
        .is_some_and(|age| age <= SESSION_IDLE_MS)
        && iso_from_epoch_millis(stamp).is_ok_and(|iso| iso == timestamp)
}

/// Read exactly one active Work from the usual authenticated profile, with
/// the same owner, raw seal, latest summary and clear fence as Read. For first
/// bind, the caller must already know the selected alias is authorized and
/// must settle its compare-and-set through the ordinary Work writer before
/// dispatching the requested effect.
pub fn admit_active_work(
    db: &mut Connection,
    work_id: &str,
    principal: &str,
    policy: ActiveWorkPolicy<'_>,
) -> Result<ActiveWorkOwner, ReadWorkError> {
    verify_work_row(db, work_id, principal, policy, false, |_, _| {}).map(ActiveWorkOwner)
}

fn verify_work_row(
    db: &mut Connection,
    work_id: &str,
    principal: &str,
    policy: ActiveWorkPolicy<'_>,
    allow_terminal: bool,
    observe: impl FnOnce(&Connection, &VerifiedWorkRow),
) -> Result<VerifiedWorkRow, ReadWorkError> {
    use ReadWorkError::*;
    if !id_valid(work_id) || !fingerprint_valid(principal) {
        return Err(UnknownWork);
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Deferred)?;
    let meta = |key| -> Result<Option<String>, ReadWorkError> {
        Ok(tx
            .query_row("SELECT value FROM state_meta WHERE key=?1", [key], |r| {
                r.get(0)
            })
            .optional()?)
    };
    for (key, expected) in [
        ("schema_version", "2"),
        ("extension_schema_version", "6"),
        (SETTLEMENT_KEY, "1"),
    ] {
        if meta(key)?.as_deref() != Some(expected) {
            return Err(HistoryUnavailable);
        }
    }
    let clear = meta(CLEAR_REVISION_KEY)?.ok_or(HistoryUnavailable)?;
    let clear_revision = clear
        .parse::<u64>()
        .ok()
        .filter(|v| *v <= MAX_SAFE_INTEGER as u64 && v.to_string() == clear)
        .ok_or(HistoryUnavailable)?;
    let key = format!("{SEAL_PREFIX}{work_id}");
    let row = tx
        .query_row(
            "SELECT h.updated_at_ms, h.payload, s.updated_at_ms, s.status, s.workspace,
                CASE WHEN length(CAST(s.payload AS BLOB)) BETWEEN 1 AND ?3 THEN s.payload END,
                CASE WHEN length(seal.value) <= 100 THEN seal.value END
         FROM task_history h
         LEFT JOIN task_history_summaries s ON s.id=h.id
         LEFT JOIN state_meta seal ON seal.key=?2
         WHERE h.id=?1 AND length(CAST(h.payload AS BLOB)) BETWEEN 1 AND ?3",
            params![work_id, key, MAX_CURRENT_ROW],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                ))
            },
        )
        .optional()?
        .ok_or(UnknownWork)?;
    let (stamp, raw, summary_stamp, status, workspace, summary_raw, seal) = row;
    let original: Value = serde_json::from_str(&raw).map_err(|_| HistoryUnavailable)?;
    // Share the not-found result for foreign work. Do not inspect unrelated rows.
    if !same_owner(&original, principal) {
        return Err(UnknownWork);
    }
    // A durable in-flight scope revocation takes precedence over the old
    // attested row even while its replacement has not been published yet.
    if meta(&format!("{PENDING_PREFIX}{work_id}"))?.is_some() {
        return Err(HistoryUnavailable);
    }
    if !(1..=MAX_SAFE_INTEGER).contains(&stamp)
        || !exact_id(&original, work_id)
        || summary_stamp != Some(stamp)
    {
        return Err(HistoryUnavailable);
    }
    let payload_sha256 = format!("{:x}", Sha256::digest(raw.as_bytes()));
    let expected = format!("v1:{stamp}:{payload_sha256}");
    if seal
        .as_deref()
        .is_none_or(|s| !bool::from(s.as_bytes().ct_eq(expected.as_bytes())))
    {
        return Err(HistoryUnavailable);
    }
    let summary: Value = serde_json::from_str(&summary_raw.ok_or(HistoryUnavailable)?)
        .map_err(|_| HistoryUnavailable)?;
    let workspace = workspace.ok_or(HistoryUnavailable)?;
    let status = status.ok_or(HistoryUnavailable)?;
    if !exact_id(&summary, work_id)
        || !same_owner(&summary, principal)
        || original["workspace"] != workspace
        || summary["workspace"] != workspace
        || original["status"] != status
        || summary["status"] != status
        || original.get("plan") != summary.get("plan")
        || original.get("cancellationRequestedAt") != summary.get("cancellationRequestedAt")
    {
        return Err(HistoryUnavailable);
    }
    let terminal = matches!(status.as_str(), "completed" | "failed" | "cancelled");
    if terminal && !allow_terminal {
        return Err(InvalidTaskState);
    }
    if !terminal
        && (status == "cancelling"
            || original
                .get("cancellationRequestedAt")
                .is_some_and(|v| !v.is_null() && v.as_u64() != Some(0)))
    {
        return Err(InvalidTaskState);
    }
    if !terminal
        && !matches!(
            status.as_str(),
            "queued"
                | "planning"
                | "running"
                | "waiting_for_approval"
                | "blocked"
                | "validating"
                | "validation_failed"
                | "inactive"
        )
    {
        return Err(HistoryUnavailable);
    }
    let selected = match policy {
        ActiveWorkPolicy::Bound { selected_workspace } => selected_workspace,
        ActiveWorkPolicy::Unbound => None,
        ActiveWorkPolicy::FirstBind { selected_workspace }
            if !selected_workspace.is_empty()
                && selected_workspace.trim() == selected_workspace =>
        {
            Some(selected_workspace)
        }
        ActiveWorkPolicy::FirstBind { .. } => return Err(WorkspaceBindingRequired),
    };
    let (previous_workspace, workspace) = if workspace.is_empty() {
        match policy {
            ActiveWorkPolicy::FirstBind { selected_workspace } => (None, selected_workspace.into()),
            ActiveWorkPolicy::Unbound => (None, String::new()),
            ActiveWorkPolicy::Bound { .. } => return Err(WorkspaceBindingRequired),
        }
    } else {
        if matches!(policy, ActiveWorkPolicy::Unbound)
            || selected.is_some_and(|alias| alias != workspace)
        {
            return Err(WorkspaceMismatch);
        }
        (Some(workspace.clone()), workspace)
    };
    let verified = VerifiedWorkRow {
        work_id: work_id.into(),
        principal_fingerprint: principal.into(),
        workspace,
        previous_workspace,
        terminal,
        updated_at_ms: stamp as u64, // Verified positive JS-safe integer above.
        clear_revision,
        payload_sha256,
        plan: match original {
            Value::Object(mut object) => object.remove("plan"),
            _ => None,
        },
    };
    observe(&tx, &verified);
    tx.commit()?;
    Ok(verified)
}

#[cfg(test)]
mod tests;
