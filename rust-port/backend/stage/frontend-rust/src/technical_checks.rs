//! Released Troubleshooting → Technical connection checks disclosure.
//! This recipe does not run a check, read a report, or touch log data.

use std::fmt::Write;

pub const SCHEMA: u8 = 1;
pub const MAX_BYTES: usize = 2_048;

const LOCAL: [(&str, &str); 4] = [
    ("running", "Passed"),
    ("starting", "Checking"),
    ("failed", "Failed"),
    ("stopped", "Unavailable"),
];

const STATES: [(&str, &str, bool, bool); 5] = [
    ("Passed", "ok", true, false),
    ("Checking", "working", false, false),
    ("Failed", "bad", false, true),
    ("Unavailable", "warn", false, true),
    ("Not run", "warn", false, false),
];

// These descriptors verify the normal backend's explicit Not run receipts.
// No row is ever rendered solely because it is known to this table.
const RECEIPTS: [(&str, &str, &str); 3] = [
    (
        "terminal-runtime",
        "Terminal runtime",
        "Native terminal runtime was not checked.",
    ),
    ("git-cli", "Git CLI", "A Git command was not run."),
    (
        "git-workspace",
        "Selected project Git working tree",
        "The Git working tree was not checked.",
    ),
];

pub fn recipe() -> String {
    let mut out = format!(
        r#"{{"schemaVersion":{SCHEMA},"layout":{{"disclosure":"diagnostic-technical-checks","title":"Technical connection checks","counter":"settings-help","grid":"system-check-grid","card":"system-check-card","head":"system-check-card-head","cardTitle":"system-check-title","detail":"system-check-detail","localTitle":"Local service","recordedPrefix":"Recorded service state: ","separator":" of ","suffix":" passed"}},"local":["#
    );
    for (index, (recorded, label)) in LOCAL.into_iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        write!(out, r#"["{recorded}","{label}"]"#).unwrap();
    }
    out.push_str(r#"],"states":["#);
    for (index, (label, tone, passed, attention)) in STATES.into_iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        write!(out, r#"["{label}","{tone}",{passed},{attention}]"#).unwrap();
    }
    out.push_str(r#"],"receipts":["#);
    for (index, (id, title, detail)) in RECEIPTS.into_iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        write!(out, r#"["{id}","{title}","{detail}"]"#).unwrap();
    }
    out.push_str("]}");
    assert!(out.len() <= MAX_BYTES);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_states_preserve_unavailable_attention_and_untested_nonpass() {
        assert_eq!(LOCAL[3], ("stopped", "Unavailable"));
        assert_eq!(STATES[3], ("Unavailable", "warn", false, true));
        assert_eq!(STATES[4], ("Not run", "warn", false, false));
        assert_eq!(STATES.iter().filter(|item| item.2).count(), 1);
        let wire = recipe();
        assert!(wire.len() < MAX_BYTES);
        assert!(wire.contains(r#"["Not run","warn",false,false]"#));
        assert!(wire.contains("A Git command was not run."));
        assert!(!wire.contains("https:"));
        assert!(!wire.contains("endpoint"));
    }
}
