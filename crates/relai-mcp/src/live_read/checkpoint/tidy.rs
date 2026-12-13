//! Configured active-Work Tidy Plan only. A plan grants no right to apply
//! it. The journal writer can acknowledge one fixed plan, never a deletion.
use super::{INVALID, Record, store};
use crate::installed_action_protocol::{ActionResult, EffectChannel};
use relai_config_domain::{epoch_millis, iso_from_epoch_millis};
use relai_read_action::ConfiguredReadRoot;
use ring::rand::{SecureRandom, SystemRandom};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{collections::BTreeSet, fs::File, path::PathBuf};

#[cfg(test)]
mod tests;

const UNAVAILABLE: &str = "TIDY_PLAN_UNAVAILABLE";
const MODE: &str = "session_untracked";
const TTL: u64 = 900;

pub(super) fn limit(args: &Map<String, Value>) -> Result<usize, &'static str> {
    if args.get("action").and_then(Value::as_str) != Some("tidy_plan")
        || !args
            .get("workspace")
            .and_then(Value::as_str)
            .is_some_and(|s| !matches!(s.trim(), "" | "." | ".."))
        || !args
            .get("work_id")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
        || args.get("mode").is_some_and(|v| v != MODE)
        || args.keys().any(|k| {
            !matches!(
                k.as_str(),
                "action" | "workspace" | "work_id" | "mode" | "maxCandidates"
            )
        })
    {
        return Err(INVALID);
    }
    // Match Array.slice on the already validated numeric argument.
    args.get("maxCandidates")
        .map_or(Some(50.), Value::as_f64)
        .filter(|n| (1.0..=100.0).contains(n))
        .map(|n| n.trunc() as usize)
        .ok_or(INVALID)
}

#[derive(Default)]
pub(super) struct Publication {
    observed: bool,
    linked: bool,
}

impl Publication {
    pub(super) fn outcome(self, result: ActionResult) -> ActionResult {
        match result {
            Err(_) if self.linked => Err("TIDY_PLAN_OUTCOME_UNKNOWN"),
            Err(_) if self.observed => Ok(json!({"ok":false,"errorCode":"TIDY_PLAN_NOT_PUBLISHED",
                "error":"The tidy plan was not saved."})),
            other => other,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Inventory {
    has_task_integrity: bool,
    untracked: Vec<String>,
    owned: BTreeSet<String>,
    conflicting: BTreeSet<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Labels {
    allowed: Vec<bool>,
}

fn base36(mut n: u64) -> String {
    let mut out = String::new();
    loop {
        out.push(char::from_digit((n % 36) as u32, 36).expect("base 36 digit"));
        n /= 36;
        if n == 0 {
            break;
        }
    }
    out.chars().rev().collect()
}

fn plan_id(now: u64) -> Result<String, &'static str> {
    let mut random = [0_u8; 6];
    SystemRandom::new()
        .fill(&mut random)
        .map_err(|_| UNAVAILABLE)?;
    let suffix = random
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    Ok(format!("tidy_{}_{suffix}", base36(now)))
}

pub(super) struct Owner<'a> {
    pub profile: &'a File,
    pub held: &'a ConfiguredReadRoot,
    pub private_paths: &'a [PathBuf],
    pub alias: &'a str,
    pub root: &'a str,
    pub work_id: &'a str,
}

impl Owner<'_> {
    pub(super) fn run(
        &self,
        channel: &mut dyn EffectChannel,
        limit: usize,
        mut check: impl FnMut() -> Result<(), &'static str>,
        publication: &mut Publication,
    ) -> ActionResult {
        let request = |step: &str| {
            json!({"step":step,"workspace":self.alias,
            "root":self.root,"workId":self.work_id})
        };
        let facts: Inventory = serde_json::from_value(channel.tidy_probe(request("inventory"))?)
            .map_err(|_| UNAVAILABLE)?;
        check()?;
        if !facts.has_task_integrity {
            return Ok(
                json!({"ok":false,"workspace":self.alias,"operation":"workspaceTidyPlan",
                "mode":MODE,"candidateCount":0,"candidates":[],"skipped":[],"reason":"no_session_baseline",
                "message":"Task integrity is unavailable, so exclusive ownership of untracked files could not be verified."}),
            );
        }
        // Keep the first occurrence in Git order. Only affirmative exclusive
        // ownership admits a file. Apply the cap before any file inspection.
        let mut seen = BTreeSet::new();
        let indices = facts
            .untracked
            .iter()
            .enumerate()
            .filter_map(|(i, path)| {
                (facts.owned.contains(path)
                    && !facts.conflicting.contains(path)
                    && seen.insert(path.as_str()))
                .then_some(i)
            })
            .take(limit)
            .collect::<Vec<_>>();
        let mut labels = request("labels");
        labels["indices"] = json!(indices);
        let reply = channel.tidy_probe(labels)?;
        publication.observed = true;
        check()?;
        let Labels { allowed } = serde_json::from_value(reply).map_err(|_| UNAVAILABLE)?;
        if indices.len() != allowed.len() {
            return Err(UNAVAILABLE);
        }
        let mut candidates = Vec::new();
        let mut skipped = Vec::new();
        for (i, admitted) in indices.into_iter().zip(allowed) {
            let path = &facts.untracked[i];
            let result = if admitted {
                self.held
                    .tidy_candidate(self.profile, self.private_paths, path)
            } else {
                Err("file unavailable")
            };
            match result {
                Ok((sha,size,mtime)) => candidates.push(json!({"path":path,"action":"tidy_untracked_file",
                    "status":"untracked","owner":"session",
                    "reason":"untracked file owned by the current workspace session",
                    "sha256":sha,"sizeBytes":size,"modifiedAt":iso_from_epoch_millis(mtime).map_err(|_|UNAVAILABLE)?})),
                Err(reason) => skipped.push(json!({"path":path,"reason":reason})),
            }
        }
        check()?;
        let now = epoch_millis().map_err(|_| UNAVAILABLE)?;
        let created = iso_from_epoch_millis(now).map_err(|_| UNAVAILABLE)?;
        let expires = iso_from_epoch_millis(now.checked_add(TTL * 1000).ok_or(UNAVAILABLE)?)
            .map_err(|_| UNAVAILABLE)?;
        let id = plan_id(now)?;
        let plan = json!({"id":id,"workspace":self.alias,"root":self.root,"taskId":self.work_id,
            "mode":MODE,"createdAt":created,"expiresAt":expires,"candidates":candidates,"skipped":skipped});
        let mut bytes = serde_json::to_string_pretty(&plan).map_err(|_| UNAVAILABLE)?;
        bytes.push('\n');
        if bytes.len() > 8 * 1024 * 1024 {
            return Err(UNAVAILABLE);
        }
        // Match the existing plan consumer's non-unicode JS replacement:
        // one underscore per unsafe UTF-16 code unit, including surrogate pairs.
        let key = self
            .alias
            .encode_utf16()
            .map(|v| {
                u8::try_from(v)
                    .ok()
                    .filter(|b| b.is_ascii_alphanumeric() || b"_.-".contains(b))
                    .map(char::from)
                    .unwrap_or('_')
            })
            .collect();
        let record = Record {
            key,
            id,
            bytes,
            response: String::new(),
        };
        store::publish_tidy(
            self.profile,
            &record,
            &mut publication.linked,
            &mut check,
            || {
                let mut append = request("journal");
                append["planId"] = json!(record.id);
                append["candidateCount"] = json!(candidates.len());
                let ack = channel.tidy_probe(append)?;
                if ack != json!({"planId":record.id,"candidateCount":candidates.len()}) {
                    return Err(UNAVAILABLE);
                }
                Ok(())
            },
        )?;
        Ok(
            json!({"ok":true,"workspace":self.alias,"operation":"workspaceTidyPlan","mode":MODE,
            "planId":record.id,"expiresAt":expires,"ttlSeconds":TTL,"candidateCount":candidates.len(),
            "skippedCount":skipped.len(),"candidates":candidates,"skipped":skipped,
            "next":if candidates.is_empty(){"No session-owned untracked files were found."}
              else{"Call relai_changes with action \"tidy_run\" and this planId to apply this bounded tidy plan."}}),
        )
    }
}
