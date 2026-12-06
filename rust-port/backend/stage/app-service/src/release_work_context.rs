//! Explicit continuation context for only the current recorder-owned projectless Work.
//! No bootstrap data, filesystem, project binding, host hint, old session, or Goal.
use super::{Fault, Result, Scope, plan_event, read_tx, retained, safe_text};
use super::plan_event::{OwnedWorkInvocation, PlanEventFence};
use rusqlite::{Connection, TransactionBehavior};
use serde_json::{Value, json};

/// Called below the existing transport owner/selection guard, with a fresh
/// server-generated invocation and that attachment's live recording fence.
pub(crate) fn context_owned(
    db: &mut Connection,
    scope: &Scope,
    args: &Value,
    fence: &PlanEventFence,
    operation: OwnedWorkInvocation,
) -> Result<(Value, PlanEventFence)> {
    let fields = args.as_object().ok_or(Fault::InvalidInput)?;
    if args["work_id"].as_str() != Some(scope.work.as_str()) {
        return Err(Fault::WorkUnavailable);
    }
    if args["action"] != "context"
        || args["bootstrap"] != "none"
        || fields.keys().any(|key| !matches!(key.as_str(), "action" | "work_id" | "bootstrap"))
    {
        return Err(Fault::InvalidInput);
    }
    let tx = read_tx(db, TransactionBehavior::Immediate)?;
    let row = retained(&tx, scope)?;
    if row.value["status"] != "planning" {
        return Err(Fault::InvalidTaskState);
    }
    plan_event::eligible(&tx, scope, &row)?;
    if row.value["activeCalls"].as_u64() != Some(0)
        || !row.value["currentOperations"].as_array().is_some_and(|a| a.is_empty())
    {
        return Err(Fault::WorkUnavailable);
    }
    let title = label(&row.value, "title", 100)?;
    let objective = label(&row.value, "objective", 500)?;
    let intent = row.value["intent"].as_str().filter(|intent| matches!(
        *intent,
        "review" | "investigation" | "migration" | "bugfix" | "refactor"
            | "cleanup" | "documentation" | "release" | "performance"
            | "feature" | "other"
    )).ok_or(Fault::WorkUnavailable)?;
    let reply = json!({
        "ok":true, "work_id":scope.work, "status":"planning", "identity":"work_session",
        "title":title, "objective":objective, "intent":intent,
        "nextAction":format!("Use work_id \"{}\" for this goal. No project is bound yet; keep the durable plan updated and name an authorized workspace on the first project operation if one becomes necessary.", scope.work)
    });
    let committed = plan_event::record_context(&tx, scope, row, fence, operation)?;
    tx.commit().map_err(|_| Fault::Persistence)?;
    Ok((reply, committed))
}

fn label<'a>(row: &'a Value, field: &str, cap: usize) -> Result<&'a str> {
    row[field].as_str()
        .filter(|raw| !raw.is_empty() && safe_text(raw, cap) == *raw)
        .ok_or(Fault::WorkUnavailable)
}
