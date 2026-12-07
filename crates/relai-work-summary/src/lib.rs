//! Compact, factual Work summaries from an already-authorized projection.
//! The caller owns actor/workspace checks, record lookup, and continuity.
//! This crate has no repository, storage, process or transport capabilities.
#![forbid(unsafe_code)]

mod input;
use input::{Object, Session};
use serde::Serialize;
use std::collections::HashSet;

pub const MAX_INPUT_BYTES: usize = 64 * 1024;

// The serialized form omits absent fields exactly as the stock recovery view.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    #[serde(skip_serializing_if = "String::is_empty")]
    goal: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    summary: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    changes: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    plan: Option<Plan>,
    #[serde(skip_serializing_if = "String::is_empty")]
    validation: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    host_context_summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    current: Option<Current>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    recent_evidence: Vec<Recovery>,
    #[serde(skip_serializing_if = "String::is_empty")]
    status: String,
}
#[derive(Debug, Serialize)]
struct Plan {
    revision: i64,
    steps: Vec<Step>,
}
#[derive(Debug, Serialize)]
struct Step {
    id: String,
    title: String,
    status: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    detail: String,
}
#[derive(Debug, Default, PartialEq, Serialize)]
struct Current {
    #[serde(skip_serializing_if = "String::is_empty")]
    stage: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    activity: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    tool: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    outcome: String,
}
#[derive(Debug, Default, PartialEq, Serialize)]
struct Recovery {
    #[serde(skip_serializing_if = "String::is_empty")]
    kind: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    outcome: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    tool: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    summary: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    check: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    paths: Vec<String>,
}

// ECMAScript WhiteSpace + LineTerminator. Rust trim() also removes U+0085,
// and, unlike JS trim(), would leave U+FEFF.
fn trim(s: &str) -> &str {
    s.trim_matches(|c| {
        matches!(c, '\u{0009}'..='\u{000d}' | ' ' | '\u{00a0}' | '\u{1680}' |
                    '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' |
                    '\u{205f}' | '\u{3000}' | '\u{feff}')
    })
}
fn fallback<'a>(value: &'a str, other: &'a str) -> &'a str {
    trim(if value.is_empty() { other } else { value })
}
fn paths<'a>(values: impl Iterator<Item = &'a str>, limit: usize) -> Vec<String> {
    let mut seen = HashSet::new();
    values
        .map(trim)
        .filter(|&s| !s.is_empty() && seen.insert(s))
        .take(limit)
        .map(str::to_owned)
        .collect()
}
fn plan(p: input::Plan) -> Option<Plan> {
    let steps = p
        .steps
        .into_iter()
        .enumerate()
        .filter_map(|(index, Object(step))| {
            let title = trim(&step.title);
            if title.is_empty() {
                return None;
            }
            Some(Step {
                id: if step.id.is_empty() {
                    format!("step-{}", index + 1)
                } else {
                    trim(&step.id).to_owned()
                },
                title: title.to_owned(),
                status: fallback(&step.status, "pending").to_owned(),
                detail: trim(&step.detail).to_owned(),
            })
        })
        .collect::<Vec<_>>();
    (!steps.is_empty()).then_some(Plan {
        revision: p.revision.max(0),
        steps,
    })
}
fn activity(Object(e): Object<input::Event>) -> Option<Recovery> {
    let outcome = trim(&e.status);
    if matches!(trim(&e.internal_operation), "work.begin" | "work.status") || outcome == "running" {
        return None;
    }
    let evidence = Recovery {
        outcome: outcome.to_owned(),
        tool: trim(&e.tool).to_owned(),
        summary: fallback(&e.summary, &e.message).to_owned(),
        paths: paths(
            std::iter::once(e.workspace_relative_path.as_str())
                .chain(e.changed_files.iter().map(String::as_str)),
            5,
        ),
        ..Default::default()
    };
    if evidence == Recovery::default() {
        return None;
    }
    let kind = trim(&e.category);
    Some(Recovery {
        kind: if kind.is_empty() { "activity" } else { kind }.to_owned(),
        ..evidence
    })
}
fn evidence(Object(e): Object<input::Evidence>) -> Option<Recovery> {
    let r = Recovery {
        kind: trim(&e.kind).to_owned(),
        outcome: trim(&e.outcome).to_owned(),
        tool: trim(&e.source_tool).to_owned(),
        check: trim(&e.command_id).to_owned(),
        paths: paths(e.paths.iter().map(String::as_str), 5),
        ..Default::default()
    };
    (r != Recovery::default()).then_some(r)
}

/// Decode a strict, size-bounded projection and produce the compact Work task
/// fields. Returns None for invalid or out-of-contract input, never a partial
/// view. Continuity is a separate host observation, not a compactor input.
pub fn compact_session_json(bytes: &[u8]) -> Option<Summary> {
    if bytes.len() > MAX_INPUT_BYTES {
        return None;
    }
    let Object(s) = serde_json::from_slice::<Object<Session>>(bytes).ok()?;
    if s.plan
        .as_ref()
        .is_some_and(|p| p.0.revision.unsigned_abs() > (1u64 << 53) - 1)
    {
        return None;
    }
    let current = Current {
        stage: trim(&s.current_stage).to_owned(),
        activity: fallback(&s.current_activity, &s.operation).to_owned(),
        tool: trim(&s.last_tool).to_owned(),
        outcome: trim(&s.last_outcome).to_owned(),
    };
    // For events the stock contract removes ineligible items BEFORE taking the last
    // three; for fallback evidence it takes the last three BEFORE removing empties.
    let mut recent = s
        .events
        .into_iter()
        .rev()
        .filter_map(activity)
        .take(3)
        .collect::<Vec<_>>();
    if recent.is_empty() {
        recent = s
            .workflow_evidence
            .into_iter()
            .rev()
            .take(3)
            .filter_map(evidence)
            .collect();
    }
    recent.reverse();
    Some(Summary {
        goal: fallback(&s.objective, &s.title).to_owned(),
        summary: fallback(&s.result_summary, &s.summary).to_owned(),
        changes: paths(s.changed_files.iter().map(String::as_str), input::MAX_ITEMS),
        plan: s.plan.and_then(|Object(p)| plan(p)),
        validation: fallback(&s.validation_status, &s.validation).to_owned(),
        host_context_summary: trim(&s.context_summary).to_owned(),
        current: (current != Current::default()).then_some(current),
        recent_evidence: recent,
        status: trim(&s.status).to_owned(),
    })
}

#[cfg(test)]
mod tests;
