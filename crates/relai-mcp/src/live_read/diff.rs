//! Public live Changes Diff. The admitted host can observe Git and open bounded
//! prefixes by ordinal only. Scope, request planning, presentation, redaction
//! and the pre-display receipt belong to this action, never to a JS Diff body.
use crate::installed_action_protocol::{ActionResult, EffectChannel};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use relai_review_presentation::{
    BUDGET_EXHAUSTED, DisplayLabel, MAX_DIFF_BYTES, ReviewLimit, Untracked, UntrackedStep,
    clip_text, next_untracked,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

mod sensitive;
#[cfg(test)]
mod tests;

const FAIL: &str = "REVIEW_DIFF_UNAVAILABLE";

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    original_path: Option<String>,
    index_status: String,
    worktree_status: String,
    untracked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    opaque_directory: Option<bool>,
    raw: String,
    owner: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Candidate {
    // Normalized label and sensitivity come from the host's shared OS policy.
    label: String,
    sensitive: bool,
    entry: Entry,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Counts {
    ahead: usize,
    behind: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Status {
    branch_raw: String,
    branch: Option<String>,
    ahead_behind: Option<Counts>,
    baseline_source: Option<String>,
    filter: Option<String>,
    task_paths: Option<BTreeSet<String>>,
    mixed: Vec<String>,
    uncertain: bool,
    inventory: Option<Vec<String>>,
    entries: Vec<Candidate>,
    decimal: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Tracked {
    stdout: String,
    stderr: String,
    exit_code: Option<i32>,
    truncated: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Prefix {
    bytes: String,
    incomplete: bool,
}

fn probe<T: DeserializeOwned>(
    channel: &mut dyn EffectChannel,
    turn: Value,
) -> Result<T, &'static str> {
    serde_json::from_value(channel.diff_probe(turn)?).map_err(|_| FAIL)
}

fn sorted(mut paths: Vec<String>) -> Vec<String> {
    // Match ECMAScript's default ordering, including astral characters.
    paths.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    paths.dedup();
    paths
}

impl Status {
    fn select(&self, task: bool, redacted: bool) -> Result<Vec<usize>, &'static str> {
        if self.task_paths.is_some() != task || self.entries.len() > 131_072 {
            return Err(FAIL);
        }
        let allowed = |path: &str| {
            self.task_paths
                .as_ref()
                .is_none_or(|paths| paths.contains(path))
        };
        if self.filter.as_deref().is_some_and(|p| !allowed(p)) {
            return Err(FAIL);
        }
        let mut selected = Vec::new();
        for (i, file) in self.entries.iter().enumerate() {
            if file.entry.opaque_directory == Some(true)
                || file.label.is_empty()
                || !allowed(&file.label)
                || self.filter.as_ref().is_some_and(|s| s != &file.label)
            {
                continue;
            }
            if self.filter.is_some() && file.sensitive && !redacted {
                return Err(FAIL);
            }
            selected.push(i);
        }
        let key = |i: usize| self.entries[i].label.as_str();
        selected.sort_by(|a, b| key(*a).encode_utf16().cmp(key(*b).encode_utf16()));
        selected.dedup_by(|a, b| key(*a) == key(*b));
        Ok(selected)
    }

    fn project(&self, body: &mut Value, selected: &[usize]) {
        let files: Vec<&str> = selected
            .iter()
            .map(|&i| self.entries[i].label.as_str())
            .collect();
        let reviewed: BTreeSet<_> = files.iter().copied().collect();
        let entries: Vec<_> = self
            .entries
            .iter()
            .map(|f| &f.entry)
            .filter(|entry| reviewed.contains(entry.path.as_str()))
            .collect();
        let group = |kind: &str, untracked: bool| {
            entries
                .iter()
                .filter(|e| {
                    e.opaque_directory != Some(true)
                        && e.owner == kind
                        && (!untracked || e.untracked)
                })
                .map(|e| &e.path)
                .collect::<Vec<_>>()
        };
        let mut status = String::new();
        if !self.branch_raw.is_empty() {
            status.push_str(&self.branch_raw);
            status.push('\n');
        }
        for entry in &entries {
            status.push_str(&entry.raw);
            status.push('\n');
        }
        body["status"] = json!(status);
        body["branch"] = json!(self.branch);
        body["aheadBehind"] = json!(self.ahead_behind);
        body["statusEntries"] = json!(entries);
        body["sessionChangedFiles"] = json!(group("session", false));
        body["baselineChangedFiles"] = json!(group("baseline", false));
        body["untrackedSessionFiles"] = json!(group("session", true));
        body["untrackedBaselineFiles"] = json!(group("baseline", true));
        body["reviewedFiles"] = json!(files);
        if let Some(path) = &self.filter {
            body["path"] = json!(path);
        }
        if let Some(source) = &self.baseline_source {
            body["baselineSource"] = json!(source);
        }
        body["excludedWorkspaceFilesComplete"] = json!(self.inventory.is_some());
        if let Some(inventory) = &self.inventory {
            let excluded = match &self.task_paths {
                Some(owned) => sorted(
                    inventory
                        .iter()
                        .filter(|p| !owned.contains(*p))
                        .cloned()
                        .collect(),
                ),
                None => self
                    .entries
                    .iter()
                    .filter(|f| f.entry.opaque_directory == Some(true))
                    .map(|f| f.entry.path.clone())
                    .collect(),
            };
            body["excludedWorkspaceFiles"] = json!(excluded);
        }
        if self.task_paths.is_some() {
            let mixed = sorted(
                self.mixed
                    .iter()
                    .filter(|p| reviewed.contains(p.as_str()))
                    .cloned()
                    .collect(),
            );
            body["scopeGranularity"] = json!("path");
            body["mixedOwnershipPaths"] = json!(mixed);
            if !mixed.is_empty() {
                body["mixedOwnershipWarning"] = json!(
                    "Paths with mixed ownership include all their hunks. Path filtering cannot separate task changes from unrelated changes within one file."
                );
            }
            if self.uncertain {
                body["scopeUncertain"] = json!(true);
                body["scopeWarning"] = json!(
                    "Task change tracking is incomplete; other changes may exist. Do not assume this scoped review proves no other files changed."
                );
            }
        }
    }
}

fn append_untracked(
    channel: &mut dyn EffectChannel,
    entries: &[Candidate],
    ordinary: &[usize],
    limit: usize,
    tracked: &mut Tracked,
) -> Result<bool, &'static str> {
    let mut omitted = false;
    for &index in ordinary {
        let item = &entries[index];
        if !item.entry.untracked || item.entry.path != item.label {
            continue;
        }
        let remaining = limit.saturating_sub(tracked.stdout.len());
        let UntrackedStep::Read(budget) = next_untracked(remaining).ok_or(FAIL)? else {
            tracked.stdout.push_str(BUDGET_EXHAUSTED);
            tracked.truncated = true;
            break;
        };
        let label = DisplayLabel::new(&item.label).ok_or(FAIL)?;
        let ceiling = budget.prefix_ceiling(label);
        let reply: Option<Prefix> = probe(
            channel,
            json!({"step":"prefix","index":index,"limit":ceiling}),
        )?;
        let bytes;
        let source = match reply {
            None => Untracked::Unavailable,
            Some(prefix) => {
                if prefix.bytes.len() > ceiling.div_ceil(3) * 4 {
                    return Err(FAIL);
                }
                bytes = STANDARD.decode(prefix.bytes).map_err(|_| FAIL)?;
                Untracked::Captured {
                    label,
                    bytes: &bytes,
                    incomplete: prefix.incomplete,
                }
            }
        };
        let rendered = budget
            .render(source, |part| tracked.stdout.push_str(part))
            .ok_or(FAIL)?;
        tracked.truncated |= rendered.truncated;
        omitted |= rendered.read_omitted;
    }
    Ok(omitted)
}

pub(super) fn run(
    channel: &mut dyn EffectChannel,
    alias: &str,
    root: &str,
    work_id: Option<&str>,
    scope: &str,
    args: &Map<String, Value>,
) -> ActionResult {
    let staged = args.get("staged").and_then(Value::as_bool).unwrap_or(false);
    let redacted = args
        .get("redactSensitive")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty());
    let status: Status = probe(
        channel,
        json!({"step":"status","workspace":alias,"root":root,
        "workId":work_id,"scope":scope,"path":path,"staged":staged,"redacted":redacted}),
    )?;
    if path.is_some() != status.filter.is_some() {
        return Err(FAIL);
    }
    let limit = args
        .get("maxBytes")
        .and_then(Value::as_f64)
        .unwrap_or(1_048_576.0)
        .clamp(1000.0, MAX_DIFF_BYTES as f64);
    // Preserve the exact public ECMAScript decimal spelling even if a JSON
    // parser rounded the last bit. It cannot control the authorized byte cap.
    let decimal = status.decimal.as_deref().unwrap_or_default();
    let display = if decimal.is_empty() {
        limit.to_string()
    } else {
        let exact = decimal.parse::<f64>().map_err(|_| FAIL)?;
        if exact.to_bits().abs_diff(limit.to_bits()) > 1 {
            return Err(FAIL);
        }
        decimal.to_owned()
    };
    let bytes = display.parse::<f64>().map_err(|_| FAIL)? as usize;
    let cap = ReviewLimit::decimal(bytes, &display).ok_or(FAIL)?;
    let selected = status.select(scope == "task", redacted)?;
    let (ordinary, sensitive): (Vec<_>, Vec<_>) = selected
        .iter()
        .copied()
        .partition(|&i| !status.entries[i].sensitive);
    let full = scope == "workspace" && status.filter.is_none() && selected.is_empty();
    let mut tracked: Tracked = probe(
        channel,
        json!({"step":"tracked","indices":ordinary,"full":full}),
    )?;
    if !full
        && ordinary.is_empty()
        && (!tracked.stdout.is_empty()
            || !tracked.stderr.is_empty()
            || tracked.exit_code != Some(0)
            || tracked.truncated)
    {
        return Err(FAIL);
    }
    let omitted =
        !staged && append_untracked(channel, &status.entries, &ordinary, bytes, &mut tracked)?;
    let requested = if redacted { sensitive } else { Vec::new() };
    let facts = probe(channel, json!({"step":"summaries","indices":requested}))?;
    let (sensitive_json, complete) = sensitive::render(&status.entries, &requested, facts)?;
    // Hash the accumulated text and the originally ordered metadata before
    // applying the second, public display cap.
    let hash = Sha256::new()
        .chain_update(tracked.stdout.as_bytes())
        .chain_update(sensitive_json.as_bytes())
        .finalize();
    let clipped = clip_text(&tracked.stdout, cap);
    let text = match clipped.marker {
        Some(marker) => format!("{}{marker}", clipped.prefix),
        None => clipped.prefix.to_owned(),
    };
    let mut body = json!({"ok":complete && tracked.exit_code==Some(0),"workspace":alias,
        "staged":staged,"redactSensitive":redacted,"reviewScope":scope,"reviewedScope":scope,
        "reviewHash":format!("{hash:x}"),"diff":text,
        "diffTruncated":tracked.truncated||clipped.marker.is_some(),"untrackedReadOmitted":omitted,
        "sensitiveValuesReturned":false,"exitCode":tracked.exit_code});
    if !tracked.stderr.is_empty() {
        body["stderr"] = json!(tracked.stderr);
    }
    if !complete {
        body["error"] = json!(
            "Sensitive review evidence is unavailable or incomplete; no key changes were inferred for unavailable versions."
        );
        body["errorCode"] = json!("SENSITIVE_REVIEW_UNAVAILABLE");
    }
    status.project(&mut body, &selected);
    let mut encoded = serde_json::to_string(&body).map_err(|_| FAIL)?;
    encoded.pop();
    encoded.push_str(",\"sensitiveReview\":");
    encoded.push_str(&sensitive_json);
    encoded.push('}');
    Ok(json!({"ok":true,"diffJson":encoded}))
}
