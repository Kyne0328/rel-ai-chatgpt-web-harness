//! Canonical local Commit. The existing process supervisor and private Git
//! index stay with the authenticated host. Only ordinals, booleans and fixed
//! probe names travel here. No command, path, message, or mutable handle can
//! be supplied to the Git host by the child.
use crate::installed_action_protocol::{ActionResult, EffectChannel};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::os::unix::fs::MetadataExt;

#[cfg(test)]
mod tests;

const FAIL: &str = "PUBLISH_COMMIT_UNAVAILABLE";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Inventory {
    admission: Value,
    observed: bool,
    opaque: bool,
    add_all: bool,
    explicit: bool,
    task: bool,
    dry_run: bool,
    // One digit per normalized, unique, host-admitted path.
    // 1: dirty in the status receipt, 2: overlapping ownership.
    flags: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Staged {
    complete: bool,
    unauthorized: bool,
    unchanged: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Attempt {
    complete: bool,
    not_executed: bool,
}

fn exchange<T: DeserializeOwned>(
    channel: &mut dyn EffectChannel,
    verify: &mut dyn FnMut() -> Result<(), &'static str>,
    request: Value,
) -> Result<T, &'static str> {
    verify()?;
    serde_json::from_value(channel.commit_probe(request)?).map_err(|_| FAIL)
}

fn decision(
    channel: &mut dyn EffectChannel,
    verify: &mut dyn FnMut() -> Result<(), &'static str>,
    alias: &str,
    root: &str,
    work: Option<&str>,
    coordinator: &str,
    clear_revision: Option<u64>,
) -> ActionResult {
    let info: Inventory = exchange(
        channel,
        verify,
        json!({"step":"open","alias":alias,"root":root,"workId":work,
            "coordinator":coordinator,"clearRevision":clear_revision}),
    )?;
    verify()?;
    let meta = std::fs::metadata(root).map_err(|_| FAIL)?;
    let identity = [meta.dev().to_string(), meta.ino().to_string()];
    if !meta.is_dir()
        || info.task != work.is_some()
        || !info.flags.bytes().all(|v| matches!(v, b'0'..=b'3'))
        || !info.task && !info.explicit && !info.flags.is_empty()
    {
        return Err(FAIL);
    }
    let receipt = |worktree| json!({"coordinator":coordinator,"rootIdentity":identity,"worktree":worktree});
    if info.admission == receipt("not-inside") {
        return Err("PUBLISH_COMMIT_NOT_WORKTREE");
    }
    if info.admission != receipt("inside") {
        return Err(FAIL);
    }
    let mut body = json!({"ok":false,"workspace":alias,"message":null,
        "addAll":info.add_all,"paths":"","statusBefore":null});
    let refuse = |mut result: Value, why: &str| -> ActionResult {
        result["error"] = json!(why);
        Ok(result)
    };
    if !info.observed {
        return refuse(body, "Git observation did not establish the selected file state. No files were staged or committed.");
    }
    if info.add_all && info.opaque {
        return refuse(body, "Untracked directories have incomplete file ownership. Select explicit file paths to commit.");
    }
    if info.add_all && info.explicit {
        return refuse(body, "relai_publish commit cannot combine addAll:true with explicit paths. Use addAll:true for the whole visible workspace or omit addAll for a scoped commit.");
    }

    let mut ambiguous = false;
    let mask: String = info.flags.bytes().map(|v| {
        let flags = v - b'0';
        if info.task && flags & 1 == 0 {
            '0'
        } else {
            ambiguous |= info.task && !info.explicit && flags & 2 != 0;
            '1'
        }
    }).collect();
    body["paths"] = json!(mask);
    if ambiguous {
        body["conflictPaths"] = Value::Null;
        return refuse(body, "Task-owned commit is ambiguous because these paths also contain ambient or other-task work: {conflicts}. Rel.AI preserved the working tree and refused to combine ownership implicitly.");
    }
    if !info.add_all && !mask.contains('1') {
        let error = if info.explicit {
            "None of the explicitly selected paths have changes to commit."
        } else if info.task {
            "No task-owned changed paths are available to commit. Rel.AI will not fall back to committing unrelated workspace changes."
        } else {
            "No commit paths were selected. Pass explicit paths or addAll:true."
        };
        return refuse(body, error);
    }
    let allowed: bool = exchange(channel, verify,
        json!({"step":"select","mask":mask,"addAll":info.add_all}))?;
    if !allowed {
        return Err(FAIL);
    }
    if info.dry_run {
        body["ok"] = json!(true);
        body["dryRun"] = json!(true);
        body["mutationEffect"] = json!("none");
        return Ok(body);
    }

    let staged: bool = exchange(channel, verify, json!({"step":"add"}))?;
    if !staged {
        body["add"] = Value::Null;
        return refuse(body, "Git staging failed. The visible index was not replaced.");
    }
    let files: Staged = exchange(channel, verify, json!({"step":"staged"}))?;
    if !files.complete {
        body["stagedObservation"] = Value::Null;
        return refuse(body, "Mandatory staged-file observation failed or was incomplete. No commit was attempted; the visible index was preserved.");
    }
    if files.unauthorized {
        body["secretStagedFiles"] = Value::Null;
        body["unauthorizedSecretPaths"] = Value::Null;
        return refuse(body, "Refusing to commit sensitive paths without matching commit authorization: {unauthorized}. The visible index was preserved.");
    }
    if !files.unchanged {
        return refuse(body, "The visible Git index changed outside this transaction; refusing to commit.");
    }

    let attempt: Attempt = exchange(channel, verify, json!({"step":"record"}))?;
    if attempt.complete && attempt.not_executed {
        return Err(FAIL);
    }
    body["commit"] = Value::Null;
    if !attempt.complete {
        body["mutationEffect"] = json!(if attempt.not_executed { "none" } else { "unknown" });
        return refuse(body, "Git commit did not complete successfully. The visible index was not replaced.");
    }
    body["committed"] = json!(true);
    body["mutationEffect"] = json!("applied");
    let head: bool = exchange(channel, verify, json!({"step":"head"}))?;
    if head {
        body["head"] = Value::Null;
    }
    // The exact selected paths, not any unrelated staged entry, need
    // reconciliation against HEAD before publishing the private index.
    let reconciled: bool = info.add_all
        || exchange(channel, verify, json!({"step":"reconcile"}))?;
    let published: bool = reconciled
        && exchange(channel, verify, json!({"step":"publish"}))?;
    body["indexReconciled"] = json!(published);
    let observed: bool = exchange(channel, verify, json!({"step":"after"}))?;
    if !observed {
        return refuse(body, "Commit succeeded, but later bookkeeping did not complete: {bookkeeping}");
    }
    body["statusAfter"] = Value::Null;
    if !head {
        return refuse(body, "Commit succeeded, but the resulting HEAD could not be verified.");
    }
    if !published {
        return refuse(body, "Commit succeeded, but {index}");
    }
    body["ok"] = json!(true);
    Ok(body)
}

pub(super) fn run(
    channel: &mut dyn EffectChannel,
    alias: &str,
    root: &str,
    work: Option<&str>,
    coordinator: &str,
    clear_revision: Option<u64>,
    verify: &mut dyn FnMut() -> Result<(), &'static str>,
) -> ActionResult {
    let mut body = decision(channel, verify, alias, root, work, coordinator, clear_revision)?;
    let preserved: Option<bool> = exchange(channel, verify, json!({"step":"close"}))?;
    if let Some(unchanged) = preserved {
        if body["committed"] == true || body["ok"] == true {
            return Err(FAIL);
        }
        body["indexRestored"] = json!(unchanged);
        body["indexPreserved"] = json!(unchanged);
    }
    verify()?;
    Ok(body)
}
