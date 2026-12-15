//! The normal installed Tidy Run owner. Only the queue-authorized Write
//! operation can exchange an active Work lease for this single plan claim.
use super::{Inventory, MODE, Owner, TTL, epoch_millis, iso_from_epoch_millis, store};
use crate::installed_action_protocol::{ActionResult, EffectChannel};
use relai_config_domain::storage::{existing, open_directory, stamp};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    ffi::CString,
    io::Read,
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::Path,
};

mod held;
#[cfg(test)]
mod tests;

const FAIL: &str = "TIDY_RUN_UNAVAILABLE";
const UNKNOWN: &str = "TIDY_RUN_OUTCOME_UNKNOWN";

pub(in crate::live_read::checkpoint) fn validate(
    args: &Map<String, Value>,
) -> Result<&str, &'static str> {
    let id = args
        .get("planId")
        .and_then(Value::as_str)
        .ok_or(super::INVALID)?;
    let (time, nonce) = id
        .strip_prefix("tidy_")
        .and_then(|s| s.split_once('_'))
        .ok_or(super::INVALID)?;
    if args.get("action").and_then(Value::as_str) != Some("tidy_run")
        || !args
            .get("workspace")
            .and_then(Value::as_str)
            .is_some_and(|s| !matches!(s.trim(), "" | "." | ".."))
        || !args
            .get("work_id")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
        || args
            .keys()
            .any(|k| !matches!(k.as_str(), "action" | "workspace" | "work_id" | "planId"))
        || !(1..=13).contains(&time.len())
        || !time
            .bytes()
            .all(|v| v.is_ascii_digit() || v.is_ascii_lowercase())
        || nonce.len() != 12
        || !nonce
            .bytes()
            .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
    {
        return Err(super::INVALID);
    }
    Ok(id)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Plan {
    id: String,
    root: String,
    workspace: String,
    task_id: String,
    mode: String,
    created_at: String,
    expires_at: String,
    candidates: Vec<Candidate>,
    skipped: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Candidate {
    path: String,
    action: String,
    status: String,
    owner: String,
    reason: String,
    sha256: String,
    size_bytes: u64,
    modified_at: String,
}

impl Plan {
    fn current(&self) -> Result<(), &'static str> {
        // A stock JS plan may mint its identifier a millisecond after its
        // createdAt, so validate the canonical ISO timestamps themselves.
        let now = epoch_millis().map_err(|_| FAIL)?;
        let mut low = now.saturating_sub(TTL * 1000);
        let mut high = now;
        let iso = |ms| iso_from_epoch_millis(ms).map_err(|_| FAIL);
        while low < high {
            let mid = low + (high - low) / 2;
            if iso(mid)? < self.created_at {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        if iso(low)? != self.created_at
            || iso(low.checked_add(TTL * 1000).ok_or(FAIL)?)? != self.expires_at
        {
            return Err("TIDY_PLAN_EXPIRED");
        }
        Ok(())
    }
}

impl Owner<'_> {
    pub(in crate::live_read::checkpoint) fn apply(
        &self,
        channel: &mut dyn EffectChannel,
        id: &str,
        mut check: impl FnMut() -> Result<(), &'static str>,
    ) -> ActionResult {
        let key = CString::new(super::workspace_key(self.alias)).map_err(|_| FAIL)?;
        let leaf = CString::new(format!("{id}.json")).map_err(|_| FAIL)?;
        let shelf = store::child(self.profile, c"workspace-tidy", false)?;
        let bucket = store::child(&shelf, &key, false)?;
        let (file, stat) = existing(&bucket, &leaf)
            .map_err(|_| FAIL)?
            .ok_or("TIDY_PLAN_NOT_FOUND")?;
        // SAFETY: the open descriptor owns this nonblocking claim until
        // return, including any attempted rollback. Never steal or wait.
        if stat.mode() & 0o7777 != 0o600
            || stat.len() > 8 * 1024 * 1024
            || store::mount_id(&bucket)? != store::mount_id(&file)?
            || unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0
        {
            return Err(FAIL);
        }
        let mut bytes = Vec::with_capacity(stat.len() as usize);
        (&file)
            .take(stat.len() + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| FAIL)?;
        let verify_shelf = || {
            let current = store::child(self.profile, c"workspace-tidy", false)?;
            if store::private(&current)? != store::private(&shelf)?
                || store::private(&store::child(&current, &key, false)?)?
                    != store::private(&bucket)?
            {
                return Err(FAIL);
            }
            Ok(())
        };
        let verify_claim = || {
            verify_shelf()?;
            if stamp(&file.metadata().map_err(|_| FAIL)?) != stamp(&stat)
                || stamp(&existing(&bucket, &leaf).map_err(|_| FAIL)?.ok_or(FAIL)?.1)
                    != stamp(&stat)
            {
                return Err(FAIL);
            }
            Ok(())
        };
        verify_claim()?;
        let plan: Plan = serde_json::from_slice(&bytes).map_err(|_| FAIL)?;
        if bytes.len() as u64 != stat.len()
            || plan.id != id
            || plan.root != self.root
            || plan.workspace != self.alias
            || plan.task_id != self.work_id
            || plan.mode != MODE
            || plan.candidates.len() + plan.skipped.len() > 100
        {
            return Err(FAIL);
        }
        plan.current()?;
        check()?;
        let probe = |step: &str| {
            json!({"step":step,"workspace":self.alias,
            "root":self.root,"workId":self.work_id,"planId":id})
        };
        let facts: Inventory =
            serde_json::from_value(channel.tidy_probe(probe("inventory"))?).map_err(|_| FAIL)?;
        if !facts.has_task_integrity {
            return Err(FAIL);
        }
        check()?;
        let root = open_directory(Path::new(self.root)).map_err(|_| FAIL)?;
        self.held.verify_tidy_root(self.profile, &root)?;
        let mut included = BTreeSet::new();
        let mut refused = Vec::new();
        let indices = plan
            .candidates
            .iter()
            .filter_map(|item| {
                let path = &item.path;
                facts.untracked.iter().position(|p| p == path).filter(|_| {
                    facts.owned.contains(path)
                        && !facts.conflicting.contains(path)
                        && included.insert(path)
                })
            })
            .collect::<Vec<_>>();
        let mut labels = probe("labels");
        labels["indices"] = json!(indices);
        let allowed = channel.tidy_probe(labels)?;
        if allowed != json!({"allowed":vec![true; indices.len()]}) {
            return Err(FAIL);
        }
        verify_claim()?;
        check()?;
        included.clear();
        let mut targets = Vec::new();
        let mut applied = Vec::new();
        let mut paths = Vec::new();
        for item in &plan.candidates {
            let path = &item.path;
            if item.action != "tidy_untracked_file"
                || item.status != "untracked"
                || item.owner != "session"
                || item.reason.is_empty()
                || item.modified_at.is_empty()
                || item.sha256.len() != 64
                || !item.sha256.bytes().all(|v| v.is_ascii_hexdigit())
            {
                return Err(FAIL);
            }
            let Some(_) = facts
                .untracked
                .iter()
                .position(|p| p == path)
                .filter(|_| facts.owned.contains(path) && !facts.conflicting.contains(path))
            else {
                refused.push(
                    json!({"path":path,"reason":"path is no longer session-owned and untracked"}),
                );
                continue;
            };
            // Read-only preflight uses the exact same descriptor and private
            // path exclusions as planning. Validate duplicates before de-duping.
            let (sha, size, _, _) = match self.held.tidy_candidate(
                self.profile,
                self.private_paths,
                path,
            ) {
                Ok(value) => value,
                Err(error) => {
                    refused.push(json!({"path":path,"reason":match error {
                        "missing"=>"path is missing", "not a file"=>"path is not a file", _=>"file unavailable"
                    }}));
                    continue;
                }
            };
            if sha != item.sha256 || size != item.size_bytes {
                refused.push(
                    json!({"path":path,"reason":"sha256 mismatch","expectedSha256":item.sha256,
                    "currentSha256":sha}),
                );
                continue;
            }
            if !included.insert(path) {
                continue;
            }
            let (dir, name) = held::parent(&root, path)?;
            targets.push(held::Entry::new(dir, name, sha.clone())?);
            paths.push(path.as_str());
            applied.push(
                json!({"path":path,"action":"tidied_untracked_file","sha256":sha,"sizeBytes":size}),
            );
        }
        verify_claim()?;
        check()?;
        if !refused.is_empty() {
            return Ok(
                json!({"ok":false,"workspace":self.alias,"operation":"workspaceTidyApply:preflight",
                "planId":id,"changed":false,"changedFiles":[],"applied":[],"refused":refused,
                "message":"Workspace tidy plan was not applied because one or more candidates changed since planning. Create a fresh plan."}),
            );
        }
        let mut record = held::Entry::new(
            bucket.try_clone().map_err(|_| FAIL)?,
            leaf.clone(),
            format!("{:x}", Sha256::digest(&bytes)),
        )?;
        let mut grant = probe("grant");
        grant["appliedCount"] = json!(paths.len());
        let receipt = json!({"planId":id,"appliedCount":paths.len()});
        if channel.tidy_probe(grant)? != receipt {
            return Err(FAIL);
        }
        verify_claim()?;
        let mut verify = |entries: &[held::Entry]| {
            check()?;
            plan.current()?;
            verify_shelf()?;
            self.held.verify_tidy_root(self.profile, &root)?;
            for (entry, path) in entries.iter().zip(&paths) {
                entry.verify_parent(&root, path)?;
            }
            Ok(())
        };
        held::apply(&mut record, &mut targets, &mut verify)?;
        verify(&targets).map_err(|_| UNKNOWN)?;
        let mut journal = probe("applyJournal");
        journal["appliedCount"] = json!(paths.len());
        if channel.tidy_probe(journal).map_err(|_| UNKNOWN)? != receipt {
            return Err(UNKNOWN);
        }
        verify(&targets).map_err(|_| UNKNOWN)?;
        Ok(
            json!({"ok":true,"workspace":self.alias,"operation":"workspaceTidyApply","planId":id,
            "changed":!paths.is_empty(),"changedFiles":paths,"mutationEffect":if paths.is_empty(){"none"}else{"applied"},
            "appliedCount":applied.len(),"applied":applied,
            "message": if paths.is_empty() {"Workspace tidy plan had no candidates.".to_owned()}
                else {format!("Applied workspace tidy plan to {} file(s).",paths.len())}}),
        )
    }
}
