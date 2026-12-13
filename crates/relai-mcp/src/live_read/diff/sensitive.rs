//! The privileged redaction observer never sends a value or a value hash.
//! These typed key facts become the exact, ordered v1 receipt in Rust.
use super::{Candidate, FAIL};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Keys {
    before: String,
    after: String,
    before_keys: Option<Vec<String>>,
    after_keys: Option<Vec<(String, bool)>>,
    malformed_before: Option<Vec<usize>>,
    malformed_after: Option<Vec<usize>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Summary<'a> {
    path: &'a str,
    classification: &'static str,
    status: &'static str,
    #[serde(flatten)]
    observation: Option<Availability>,
    values_returned: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Availability {
    availability: &'static str,
    before_availability: String,
    after_availability: String,
    #[serde(flatten)]
    changes: Option<Changes>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Changes {
    added_keys: Vec<String>,
    removed_keys: Vec<String>,
    changed_keys: Vec<String>,
    malformed_lines_before: Vec<usize>,
    malformed_lines_after: Vec<usize>,
}

fn availability(keys: Keys) -> Result<Availability, &'static str> {
    let valid = |s: &str| matches!(s, "absent" | "available" | "unavailable");
    if !valid(&keys.before) || !valid(&keys.after) {
        return Err(FAIL);
    }
    let complete = keys.before != "unavailable" && keys.after != "unavailable";
    let changes = if complete {
        let before = keys.before_keys.ok_or(FAIL)?;
        let after = keys.after_keys.ok_or(FAIL)?;
        let known: BTreeSet<_> = before.iter().collect();
        let new: BTreeSet<_> = after.iter().map(|(key, _)| key).collect();
        // Only parseEnv names may cross this boundary, never assignment
        // lines, hashes or diagnostic text from a failed observation.
        let valid_key = |key: &&String| {
            key.as_bytes()
                .first()
                .is_some_and(|v| v.is_ascii_alphabetic() || *v == b'_')
                && key.bytes().all(|v| v.is_ascii_alphanumeric() || v == b'_')
        };
        if !known.iter().all(valid_key)
            || !new.iter().all(valid_key)
            || known.len() != before.len()
            || new.len() != after.len()
            || (keys.before == "absent" && !before.is_empty())
            || (keys.after == "absent" && !after.is_empty())
        {
            return Err(FAIL);
        }
        let mut added = Vec::new();
        let mut changed = Vec::new();
        for (key, different) in &after {
            if !known.contains(key) {
                added.push(key.clone());
            } else if *different {
                changed.push(key.clone());
            }
        }
        Some(Changes {
            added_keys: added,
            removed_keys: before
                .iter()
                .filter(|key| !new.contains(*key))
                .cloned()
                .collect(),
            changed_keys: changed,
            malformed_lines_before: keys.malformed_before.ok_or(FAIL)?,
            malformed_lines_after: keys.malformed_after.ok_or(FAIL)?,
        })
    } else {
        if keys.before_keys.is_some()
            || keys.after_keys.is_some()
            || keys.malformed_before.is_some()
            || keys.malformed_after.is_some()
        {
            return Err(FAIL);
        }
        None
    };
    Ok(Availability {
        availability: if complete { "available" } else { "unavailable" },
        before_availability: keys.before,
        after_availability: keys.after,
        changes,
    })
}

pub(super) fn render(
    entries: &[Candidate],
    requested: &[usize],
    facts: Vec<Option<Keys>>,
) -> Result<(String, bool), &'static str> {
    if requested.len() != facts.len() {
        return Err(FAIL);
    }
    let mut complete = true;
    let mut summary = Vec::new();
    for (&index, keys) in requested.iter().zip(facts) {
        let path = entries[index].label.as_str();
        let leaf = path.rsplit('/').next().ok_or(FAIL)?.to_lowercase();
        let env = leaf == ".env" || leaf.starts_with(".env.") || leaf.starts_with(".env-");
        if env != keys.is_some() {
            return Err(FAIL);
        }
        let observation = keys.map(availability).transpose()?;
        complete &= observation.as_ref().is_none_or(|a| a.changes.is_some());
        summary.push(Summary {
            path,
            classification: if env { "environment" } else { "sensitive" },
            // Normal parsed porcelain entries have no separate public "code".
            status: "modified",
            observation,
            values_returned: false,
        });
    }
    Ok((serde_json::to_string(&summary).map_err(|_| FAIL)?, complete))
}
