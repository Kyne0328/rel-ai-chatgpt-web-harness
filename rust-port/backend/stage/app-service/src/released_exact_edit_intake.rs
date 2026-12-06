//! Pure contract for a released one-leaf exact edit. No I/O, owner issuance,
//! effect, process, launch, task, registry, new tool name, or telemetry.
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

pub(crate) type Sha256Bytes = [u8; 32];
pub(crate) const NAME: &str = "relai_edit";
const MAX_PATH_BYTES: usize = 512;
const MAX_FILE_BYTES: usize = 512 * 1024;
const MAX_TEXT_BYTES: usize = 50_000;
const PLANNER_REASON: &str =
    "exact replacement input provided without content — routing to deterministic text replacement";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Phase {
    Preview,
    Apply,
}

/// Server-owned claims supplied only after the launch writer authenticated
/// explicit consent, target/parent/index custody and freshness. Not serde,
/// not constructible from the MCP request, and not itself a filesystem grant.
pub(crate) struct TrustedOneLeaf<'a> {
    pub workspace: &'a str,
    pub path: &'a str,
    pub expected_sha256: Sha256Bytes,
    pub approved_old_text_sha256: Sha256Bytes,
    pub approved_new_text_sha256: Sha256Bytes,
    /// True only when the independent one-use owner state presently permits
    /// writing this exact payload (e.g. after a matching preview).
    pub allow_apply: bool,
}

/// Once validated, the writer can take these exact references; it still
/// independently rechecks the owning lease and returns the actual outcome.
pub(crate) struct Admitted<'a> {
    workspace: &'a str,
    path: &'a str,
    phase: Phase,
    expected_sha256: Sha256Bytes,
    old_text: &'a str,
    new_text: &'a str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EditUnavailable;

impl EditUnavailable {
    pub(crate) fn message(self) -> &'static str {
        "Exact edit unavailable."
    }

    pub(crate) fn payload(self) -> Value {
        json!({"ok":false,"mutationEffect":"none","changedFiles":[],"error":self.message()})
    }
}

fn sha(bytes: &[u8]) -> Sha256Bytes {
    Sha256::digest(bytes).into()
}

fn hex(bytes: Sha256Bytes) -> String {
    let mut encoded = String::with_capacity(64);
    use std::fmt::Write;
    for byte in bytes {
        // Formatting to String cannot fail.
        let _ = write!(encoded, "{byte:02x}");
    }
    encoded
}

fn valid_owner_binding(owner: &TrustedOneLeaf<'_>) -> bool {
    crate::workspace_profile_resource::eligible_alias(owner.workspace)
        && owner.path.len() <= MAX_PATH_BYTES
        && crate::released_read::ordinary_navigation_label(owner.path)
        && owner.path.split('/').all(|part| !part.starts_with('.'))
}

/// Release accepts omitted dryRun as Apply in its broad grammar; the caller
/// must still supply a presently applicable owner, including for Preview.
pub(crate) fn admit<'a>(
    args: &'a Value,
    owner: Option<&TrustedOneLeaf<'a>>,
) -> Result<Admitted<'a>, EditUnavailable> {
    let owner = owner.ok_or(EditUnavailable)?;
    if !valid_owner_binding(owner) {
        return Err(EditUnavailable);
    }
    let fields = args.as_object().ok_or(EditUnavailable)?;
    if fields.keys().any(|field| {
        !matches!(
            field.as_str(),
            "workspace" | "path" | "oldText" | "newText" | "expectedSha256" | "occurrence" | "dryRun"
        )
    }) || fields.get("workspace").and_then(Value::as_str) != Some(owner.workspace)
        || fields.get("path").and_then(Value::as_str) != Some(owner.path)
        || fields.get("expectedSha256").and_then(Value::as_str)
            != Some(hex(owner.expected_sha256).as_str())
        || fields
            .get("occurrence")
            .is_some_and(|value| value.as_f64() != Some(1.0))
    {
        return Err(EditUnavailable);
    }
    let phase = match fields.get("dryRun") {
        Some(Value::Bool(true)) => Phase::Preview,
        None | Some(Value::Bool(false)) if owner.allow_apply => Phase::Apply,
        _ => return Err(EditUnavailable),
    };
    let text = |field: &str| {
        fields
            .get(field)
            .and_then(Value::as_str)
            .filter(|text| text.len() <= MAX_TEXT_BYTES && !text.contains('\0'))
            .ok_or(EditUnavailable)
    };
    let old_text = text("oldText")?;
    let new_text = text("newText")?;
    if old_text.is_empty()
        || sha(old_text.as_bytes()) != owner.approved_old_text_sha256
        || sha(new_text.as_bytes()) != owner.approved_new_text_sha256
    {
        return Err(EditUnavailable);
    }
    Ok(Admitted {
        workspace: owner.workspace,
        path: owner.path,
        phase,
        expected_sha256: owner.expected_sha256,
        old_text,
        new_text,
    })
}

/// In-memory projection of a trusted pinned leaf snapshot, not an I/O
/// abstraction. The existing writer must independently verify the handle,
/// current identity, kernel mode, byte stability and protected content.
pub(crate) struct ObservedLeaf<'a> {
    pub bytes: &'a [u8],
    pub mode: u32,
    pub nlink: u64,
}

pub(crate) struct Planned<'a> {
    admitted: Admitted<'a>,
    after_sha256: Sha256Bytes,
    after_bytes: usize,
    changed: bool,
    replacement: Value,
}

impl<'a> Admitted<'a> {
    pub(crate) fn workspace(&self) -> &'a str { self.workspace }
    pub(crate) fn path(&self) -> &'a str { self.path }
    pub(crate) fn phase(&self) -> Phase { self.phase }
    pub(crate) fn expected_sha256(&self) -> Sha256Bytes { self.expected_sha256 }
    pub(crate) fn old_text(&self) -> &'a str { self.old_text }
    pub(crate) fn new_text(&self) -> &'a str { self.new_text }

    pub(crate) fn prepare(self, leaf: ObservedLeaf<'_>) -> Result<Planned<'a>, EditUnavailable> {
        if leaf.mode & 0o170000 != 0o100000
            || leaf.mode & 0o7111 != 0
            || leaf.nlink != 1
            || leaf.bytes.len() > MAX_FILE_BYTES
            || leaf.bytes.contains(&0)
            || sha(leaf.bytes) != self.expected_sha256
        {
            return Err(EditUnavailable);
        }
        let initial = std::str::from_utf8(leaf.bytes).map_err(|_| EditUnavailable)?;
        let first = initial.find(self.old_text).ok_or(EditUnavailable)?;
        let next_char = self.old_text.chars().next().ok_or(EditUnavailable)?.len_utf8();
        if initial[first + next_char..].contains(self.old_text) {
            // This scoped form also withholds overlapping alternatives. The
            // tagged nonoverlapping count alone cannot establish uniqueness.
            return Err(EditUnavailable);
        }
        // Never pass occurrence to the planner, so even explicit 1 cannot
        // select a winner from multiple matches.
        let (receipt, next) = crate::edit_plan::plan(&json!({
            "content": initial,
            "expectedSha256": hex(self.expected_sha256),
            "replacements":[{"oldText":self.old_text,"newText":self.new_text}]
        }))
        .map_err(|_| EditUnavailable)?;
        let replacement = receipt["replacements"]
            .as_array()
            .filter(|rows| rows.len() == 1 && rows[0]["matchesBefore"] == 1)
            .and_then(|rows| rows.first())
            .cloned()
            .ok_or(EditUnavailable)?;
        Ok(Planned {
            admitted: self,
            after_sha256: sha(next.as_bytes()),
            after_bytes: next.len(),
            changed: next != initial,
            replacement,
        })
    }
}

/// Passed only by the real writer after effect/current-slot reconciliation.
/// This type deliberately has no Journaled or stock successful Apply arm.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FileOutcome {
    RejectedBeforeAttempt,
    NoWrite { current_sha256: Sha256Bytes, current_bytes: usize },
    VerifiedFileOnly { current_sha256: Sha256Bytes, current_bytes: usize },
    UnknownAfterAttempt,
}

impl<'a> Planned<'a> {
    pub(crate) fn request(&self) -> &Admitted<'a> { &self.admitted }
    pub(crate) fn after_sha256(&self) -> Sha256Bytes { self.after_sha256 }
    pub(crate) fn after_bytes(&self) -> usize { self.after_bytes }
    pub(crate) fn changed(&self) -> bool { self.changed }

    /// A dry run never needed a journal at this tagged shape. The passed ID
    /// is a real server-generated request correlation, not a user argument or
    /// approval token. No proposal bytes, match positions, or content returned.
    pub(crate) fn preview(&self, operation_id: &str) -> Result<Value, EditUnavailable> {
        if self.admitted.phase != Phase::Preview || !valid_operation_id(operation_id) {
            return Err(EditUnavailable);
        }
        Ok(json!({
            "ok":true,"dryRun":true,"workspace":self.admitted.workspace,
            "operationId":operation_id,"operation":"exactReplace","path":self.admitted.path,
            "changed":self.changed,"changedFiles":[],"mutationEffect":"none",
            "oldSha256":hex(self.admitted.expected_sha256),"newSha256":hex(self.after_sha256),
            "replacements":[self.replacement],"plannerPath":"replace","plannerReason":PLANNER_REASON
        }))
    }

    /// Successful Apply only from the private verified journal path. Its stock
    /// edit fields reflect actual bytes; additional receipt is not a stock
    /// persisted task, restart decision, or Git/recovery capability.
    pub(crate) fn journaled_apply(&self, id:&str, actual_old:Sha256Bytes,
         actual_new:Sha256Bytes, actual_bytes:usize, receipt:crate::managed_edit_receipt::DurableApply)->Value {
        if self.admitted.phase != Phase::Apply || !valid_operation_id(id) || !self.changed
           || actual_old!=self.admitted.expected_sha256 || actual_new!=self.after_sha256 || actual_bytes!=self.after_bytes {
            return self.apply_effect(FileOutcome::UnknownAfterAttempt);
        }
        json!({
            "ok":true,"dryRun":false,"workspace":self.admitted.workspace,"operationId":id,
            "operation":"exactReplace","path":self.admitted.path,"changed":true,
            "changedFiles":[self.admitted.path],"mutationEffect":"applied","verified":true,
            "oldSha256":hex(actual_old),"newSha256":hex(actual_new),"bytes":actual_bytes,
            "replacements":[self.replacement],"plannerPath":"replace","plannerReason":PLANNER_REASON,
            "durableReceiptSha256":receipt.sha256
        })
    }

    /// Publish no stock success until a genuine durable journal exists.
    /// Report only a confirmed file-only effect, confirmed no-write, or
    /// uncertainty. A generic pre-attempt refusal contains no target data.
    pub(crate) fn apply_effect(&self, outcome: FileOutcome) -> Value {
        if self.admitted.phase != Phase::Apply {
            return EditUnavailable.payload();
        }
        let verifies = |hash, bytes| hash == self.after_sha256 && bytes == self.after_bytes;
        match outcome {
            FileOutcome::RejectedBeforeAttempt => EditUnavailable.payload(),
            FileOutcome::NoWrite { current_sha256, current_bytes }
                if !self.changed && verifies(current_sha256,current_bytes) =>
            {
                json!({
                    "ok":false,"dryRun":false,"workspace":self.admitted.workspace,
                    "path":self.admitted.path,"changed":false,"changedFiles":[],
                    "mutationEffect":"none","error":"No file write occurred. No durable operation receipt is available."
                })
            }
            // If no write occurred but the supplied verification is not the
            // planned no-op, do not disclose its digest or label it complete.
            FileOutcome::NoWrite { .. } => EditUnavailable.payload(),
            FileOutcome::VerifiedFileOnly { current_sha256, current_bytes }
                if self.changed && verifies(current_sha256,current_bytes) =>
            {
                json!({
                    "ok":false,"dryRun":false,"workspace":self.admitted.workspace,
                    "path":self.admitted.path,"changed":true,"changedFiles":[self.admitted.path],
                    "mutationEffect":"applied","verified":true,"bytes":current_bytes,
                    "oldSha256":hex(self.admitted.expected_sha256),"newSha256":hex(current_sha256),
                    "error":"File changed and fresh bytes verified, but no durable operation receipt is available.",
                    "next":"Do not retry this edit."
                })
            }
            FileOutcome::VerifiedFileOnly { .. } | FileOutcome::UnknownAfterAttempt => json!({
                "ok":false,"workspace":self.admitted.workspace,"mutationEffect":"unknown",
                "changedFiles":[],"possibleChangedFiles":[self.admitted.path],
                "error":"The attempted edit could not be verified. Do not retry."
            }),
        }
    }
}

fn valid_operation_id(value: &str) -> bool {
    value.strip_prefix("op_").and_then(|s| s.split_once('_')).is_some_and(|(clock, entropy)| {
        (1..=16).contains(&clock.len())
            && clock.bytes().all(|b| b.is_ascii_digit() || b.is_ascii_lowercase())
            && entropy.len() == 12
            && entropy.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// Bounded schema for an already authenticated owner. Do not register this
/// on an ordinary read or Work scope. Presence alone never grants permission.
pub(crate) fn tool(owner: Option<&TrustedOneLeaf<'_>>) -> Option<Value> {
    let _ = owner.filter(|scope| valid_owner_binding(scope))?;
    Some(json!({
        "name":NAME,"title":"Edit Local Workspace",
        "description":"Preview or apply one independently preapproved exact literal replacement to its already selected existing ordinary text file. expectedSha256 and a unique oldText match are required. No checks, Git, other targets or staged writes.",
        "inputSchema":{"type":"object","additionalProperties":false,
            "required":["workspace","path","oldText","newText","expectedSha256"],
            "properties":{
                "workspace":{"type":"string","minLength":1,"maxLength":80},
                "path":{"type":"string","minLength":1,"maxLength":MAX_PATH_BYTES},
                "oldText":{"type":"string","minLength":1,"maxLength":MAX_TEXT_BYTES},
                "newText":{"type":"string","maxLength":MAX_TEXT_BYTES},
                "expectedSha256":{"type":"string","pattern":"^[a-f0-9]{64}$"},
                "occurrence":{"type":"number","const":1},
                "dryRun":{"type":"boolean"}
            }},
        "annotations":{"readOnlyHint":false,"destructiveHint":true,
            "idempotentHint":false,"openWorldHint":false}
    }))
}

#[cfg(test)]
#[path = "released_exact_edit_intake_tests.rs"]
mod tests;
