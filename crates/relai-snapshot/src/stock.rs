//! The ordinary Snapshot plan and receipt, over owner-admitted observations.
//! Path resolution, file/manifest observation, Git, commands, skill discovery,
//! and journal reads remain host operations. This module never opens a path.
use crate::{MANIFESTS, hints, page};
use serde_json::{Value, json};

const DEFAULT_ENTRIES: f64 = 3000.0;
const MAX_ENTRIES: f64 = 20_000.0;
const MAX_SKIPPED: u32 = 200;
const RECOMMENDED_FLOW: [&str; 5] = [
    "Use the minimum tool calls needed",
    "relai_search when the code location is unknown; adaptive context is included by default",
    "relai_read only when a wider range or complete file is needed before editing",
    "relai_edit for coherent repository changes; implement related code and tests first, then validate together at the end (except essential safety checks); after a failed check rerun the affected scope",
    "Use work_id only when durable task attribution, recovery, or task-scoped ownership is useful",
];

fn clamp_entries(n: f64, default: f64) -> f64 {
    if n.is_finite() {
        n.clamp(1.0, MAX_ENTRIES)
    } else {
        default
    }
}

/// Raw numeric inputs have already received the host's Number coercion.
/// The session fact is from the owner policy, never from request arguments.
pub fn observation_plan(
    configured: f64,
    requested: f64,
    session_active: bool,
    multiplier: f64,
) -> Value {
    let configured = clamp_entries(configured, DEFAULT_ENTRIES);
    let default = if session_active {
        let multiplier = if (1.0..=10.0).contains(&multiplier) {
            multiplier
        } else {
            2.0
        };
        (configured * multiplier).floor()
    } else {
        configured
    };
    json!({
        // Preserve the stock distinction: an explicit override is clamped;
        // an absent override uses the already-resolved (possibly larger) default.
        "maxEntries": clamp_entries(requested, default),
        "budgetMultiplied": default != configured,
        "journalLimit": 10,
        "gitPathLimit": 20,
    })
}

/// Rows are ordered in wire order. Opaque host facts are addressed by name,
/// not reserialized: a stock manifest may end in an unpaired UTF-16 surrogate.
fn literal(name: &str, value: Value) -> Value {
    json!([name, "literal", value])
}
fn copy(name: &str) -> Value {
    json!([name, "copy"])
}
fn optional(name: &str) -> Value {
    json!([name, "optional"])
}
fn prefix(name: &str, count: u32) -> Value {
    json!([name, "prefix", count])
}

pub struct Observed {
    pub max_entries: f64,
    pub budget_multiplied: bool,
    pub include_files: bool,
    pub tree_truncated: bool,
    pub manifest_mask: u32,
    pub files: u32,
    pub skipped: u32,
    pub has_git: bool,
}

pub fn local_receipt(evidence: Observed) -> Vec<Value> {
    let names = MANIFESTS
        .iter()
        .enumerate()
        .filter_map(|(i, name)| (evidence.manifest_mask & (1 << i) != 0).then_some(name))
        .collect::<Vec<_>>();
    let mut receipt = vec![
        literal("ok", json!(true)),
        copy("workspace"),
        copy("root"),
        literal("manifests", json!(names)),
        copy("manifestContents"),
        copy("discoveredCommands"),
        copy("projectInstructions"),
        copy("skills"),
        copy("skillDiscovery"),
        literal("fileCount", json!(evidence.files)),
        literal("effectiveMaxEntries", json!(evidence.max_entries)),
        literal("budgetMultiplied", json!(evidence.budget_multiplied)),
    ];
    if evidence.include_files {
        receipt.push(copy("files"));
    }
    receipt.extend([
        prefix("skipped", evidence.skipped.min(MAX_SKIPPED)),
        literal("truncated", json!(evidence.tree_truncated)),
        literal(
            "hints",
            json!(hints(evidence.manifest_mask).collect::<Vec<_>>()),
        ),
    ]);
    if evidence.has_git {
        receipt.push(copy("git"));
    }
    receipt.extend([
        literal("recommendedFlow", json!(RECOMMENDED_FLOW)),
        copy("writeGuidance"),
        copy("operationJournal"),
    ]);
    receipt
}

pub fn connector_receipt(
    file_page: Option<(u32, u32)>,
    skipped: Option<u32>,
    tree_truncated: bool,
) -> Option<Vec<Value>> {
    let (total, kept) = file_page.unwrap_or_default();
    let page = page(total, kept, tree_truncated)?;
    let mut receipt = [
        "ok",
        "workspace",
        "manifests",
        "discoveredCommands",
        "projectInstructions",
        "skills",
        "skillDiscovery",
        "fileCount",
    ]
    .into_iter()
    .map(optional)
    .collect::<Vec<_>>();
    if file_page.is_some() {
        if kept > 0 {
            receipt.push(prefix("files", kept));
        }
        receipt.push(literal("returnedFileCount", json!(kept)));
    }
    receipt.push(literal("omittedFiles", json!(page.omitted)));
    if let Some(count) = skipped {
        receipt.push(literal("skippedCount", json!(count)));
    }
    receipt.push(literal("truncated", json!(page.truncated)));
    if page.omitted > 0 {
        receipt.push(literal(
            "next",
            json!("Use relai_search or targeted relai_read calls for omitted repository paths."),
        ));
    }
    receipt.extend([
        optional("hints"),
        optional("git"),
        optional("recommendedFlow"),
    ]);
    Some(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stock_explicit_and_session_budgets() {
        for (base, requested, active, multiplier, max, multiplied) in [
            (f64::NAN, f64::NAN, false, 7.0, 3000.0, false),
            (20_100.0, f64::NAN, true, f64::NAN, 40_000.0, true),
            (20_100.0, 30_000.0, true, 10.0, 20_000.0, true),
            (2.75, f64::NAN, true, 1.0, 2.0, true),
            (10.0, 1.5, true, 0.5, 1.5, true),
        ] {
            let plan = observation_plan(base, requested, active, multiplier);
            assert_eq!(plan["maxEntries"], json!(max));
            assert_eq!(plan["budgetMultiplied"], json!(multiplied));
        }
    }

    #[test]
    fn connector_excludes_local_only_fields_and_preserves_empty_page_fact() {
        let empty = connector_receipt(Some((0, 0)), Some(0), true).unwrap();
        let withheld = connector_receipt(None, None, false).unwrap();
        assert!(empty.contains(&literal("returnedFileCount", json!(0))));
        assert!(empty.contains(&literal("skippedCount", json!(0))));
        assert!(empty.contains(&literal("truncated", json!(true))));
        assert!(withheld.contains(&literal("omittedFiles", json!(0))));
        for rows in [empty, withheld] {
            assert!(!rows.iter().any(|row| {
                ["root", "files", "manifestContents", "operationJournal"]
                    .iter()
                    .any(|key| row[0] == *key)
            }));
        }
    }
}
