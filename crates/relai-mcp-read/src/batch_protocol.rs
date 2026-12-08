//! Each input slot is inherited at a fixed offset from fd 3 and was selected
//! independently of its display label. No stage here resolves or opens a path.
use super::{
    FD, display_workspace, endpoint, inherited_readonly, named, ordinary_frame, ordinary_label,
};
use serde::Deserialize;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

const RESPONSE_CAP: usize = 1024 * 1024;
const MAX_ORDINARY_BYTES: usize = 16 * 1024;
const MAX_SINGLE_WHOLE_TEXT: usize = 3 * MAX_ORDINARY_BYTES;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Control {
    version: u8,
    mode: String,
    workspace: String,
    entries: Vec<NamedEntry>,
    max_bytes: usize,
    guidance_mode: String,
}

#[derive(Deserialize)]
#[serde(transparent)]
struct NamedEntry(#[serde(deserialize_with = "named")] Entry);

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Entry {
    label: String,
    #[serde(default, deserialize_with = "endpoint")]
    start_line: Option<u64>,
    #[serde(default, deserialize_with = "endpoint")]
    end_line: Option<u64>,
}

impl Control {
    fn limit(&self, e: &Entry) -> Option<usize> {
        // Lossy UTF-8 can expand one physical byte into three. Preserve the
        // original (bounded) reply budget for a whole single file without
        // granting a larger file or changing the window/multiple-file rules.
        // Qualified labels are display metadata on ordinary *file* slots.
        // Only the host selects a configured source and supplies its FD.
        if !ordinary_label(&e.label)
            && relai_read_action::installed_secondary_suffix(&e.label).is_none()
        {
            return None;
        }
        let allowed = if self.entries.len() == 1 && e.start_line.is_none() && e.end_line.is_none() {
            MAX_SINGLE_WHOLE_TEXT
        } else {
            MAX_ORDINARY_BYTES
        };
        if !(1000..=allowed).contains(&self.max_bytes) {
            return None;
        }
        match (e.start_line, e.end_line, self.guidance_mode.as_str()) {
            (None, None, "none" | "compact" | "full") => {
                Some(self.max_bytes.min(MAX_ORDINARY_BYTES))
            }
            (Some(s), Some(t), "none") if s > 0 && t >= s && t <= 10_000_000 && t - s < 256 => {
                Some(relai_read_action::MAX_TEXT_PER_CALL)
            }
            _ => None,
        }
    }

    pub(super) fn version_if_well_formed(&self) -> Option<u8> {
        if self.mode != "ordinaryBatch"
            || !display_workspace(&self.workspace)
            || !(1..=4).contains(&self.entries.len())
        {
            return None;
        }
        let mut names = BTreeSet::new();
        for NamedEntry(row) in &self.entries {
            self.limit(row)?;
            if !names.insert(&row.label) {
                return None;
            }
        }
        Some(self.version)
    }

    pub(super) fn response(self) -> Option<Vec<u8>> {
        let mut held = Vec::with_capacity(self.entries.len());
        let mut paths = Vec::new();
        let mut ranges = Vec::new();
        for (i, NamedEntry(e)) in self.entries.iter().enumerate() {
            let cap = self.limit(e)?;
            // The fixed slot is under host control, never taken from a request.
            let file = inherited_readonly(FD + i as i32)?;
            // The canonical batch takes all inode/size observations together
            // before reading and rechecks every descriptor before returning.
            held.push((e.label.as_str(), file, cap));
            paths.push(e.label.as_str());
            if let (Some(s), Some(t)) = (e.start_line, e.end_line) {
                ranges.push(json!({"path":e.label,"startLine":s,"endLine":t}));
            }
        }
        let mut args = json!({"workspace":self.workspace,"paths":paths,"maxBytes":self.max_bytes,"guidanceMode":self.guidance_mode});
        if !ranges.is_empty() {
            args["ranges"] = ranges.into();
        }
        let files: BTreeMap<_, _> = held
            .iter()
            .map(|(label, f, cap)| (label.to_string(), (f, *cap)))
            .collect();
        let result = relai_read_action::call_installed_descriptor_files(
            &self.workspace,
            args.as_object()?,
            &files,
        )
        .ok()?;
        ordinary_frame(result, RESPONSE_CAP)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Request, request};
    use serde_json::{Value, json};
    fn frame(rows: Value) -> Value {
        json!({"version":6,"mode":"ordinaryBatch","workspace":"w","entries":rows,"maxBytes":1000,"guidanceMode":"none"})
    }
    fn accepts(v: Value) -> bool {
        matches!(request(v.to_string().as_bytes()), Some(Request::Batch(_)))
    }
    #[test]
    fn admits_only_one_to_four_distinct_named_file_selections() {
        let full = json!({"label":"src/a.md"});
        let window = json!({"label":"src/b.md","startLine":1,"endLine":256});
        let valid = frame(json!([window, full]));
        assert!(accepts(valid.clone()));
        for invalid in [
            json!([]),
            json!([full, full]),
            json!([full,{"label":"secret/key.txt"}]),
            json!([full,{"label":"b","endLine":2}]),
            json!([full,{"label":"b","startLine":null}]),
            json!([full,{"label":"b","startLine":1,"endLine":257}]),
            json!([full,{"label":"b","fd":3}]),
            json!([full, ["b", 1, 2]]),
            json!([full,{"label":"b"},{"label":"c"},{"label":"d"},{"label":"e"}]),
        ] {
            assert!(!accepts(frame(invalid)));
        }
        for (k, v) in [
            ("maxBytes", json!(999)),
            ("guidanceMode", json!("full")),
            ("fd", json!(4)),
            ("version", json!(5)),
        ] {
            let mut altered = valid.clone();
            altered[k] = v;
            assert!(!accepts(altered));
        }
        let mut allwhole = frame(json!([full,{"label":"b"}]));
        allwhole["guidanceMode"] = json!("full");
        assert!(accepts(allwhole));
        assert!(
            request(
                valid
                    .to_string()
                    .replace(
                        "\"label\":\"src/b.md\"",
                        "\"label\":\"src/b.md\",\"label\":\"b\""
                    )
                    .as_bytes()
            )
            .is_none()
        );
    }
    #[test]
    fn exact_source_slot_is_metadata_only_for_ordinary_files() {
        let got = |label: &str| accepts(frame(json!([{"label":label}])));
        let suffix = [
            "a".repeat(128),
            "b".repeat(128),
            "c".repeat(128),
            "d".repeat(125),
        ]
        .join("/");
        assert_eq!(suffix.len(), 512);
        assert!(got(&format!("source:1000/{suffix}")));
        assert!(!got(&format!("source:2/{suffix}x")));
        let mixed = json!([{"label":"a.txt"},{"label":"source:2/a.txt"},{"label":"source:3/a.txt","startLine":1,"endLine":1}]);
        assert!(accepts(frame(mixed)));
        assert!(!accepts(frame(
            json!([{"label":"source:2/a.txt"},{"label":"source:2/a.txt"}])
        )));
        for invalid in [
            "source:0/a",
            "source:1/a",
            "source:02/a",
            "source:1001/a",
            "source:+2/a",
            "source:２/a",
            "source:2 /a",
            "SOURCE:2/a",
            "source:2",
            "source:2/",
            "source:2//a",
            "source:2/../a",
            "source:2/a/./b",
            "source:2/a\\b",
            "source:2/foo:bar",
            "source:2/.git/config",
            "source:2/secrets/a",
            "source:2/a/b/c/d/e/f/g/h/i",
        ] {
            assert!(!got(invalid), "{invalid}");
        }
        for not_file in [
            json!({"version":6,"mode":"ordinaryDirectory","workspace":"w","label":"source:2/docs","maxEntries":10,"exclusions":[]}),
            json!({"version":6,"mode":"projectSkill","workspace":"w","name":"source:2/doc","maxBytes":1000}),
        ] {
            assert!(request(not_file.to_string().as_bytes()).is_none());
        }
    }

    #[test]
    fn one_row_text_budget_never_widens_the_physical_file_or_window() {
        let whole = json!({"label":"doc.md"});
        let window = json!({"label":"doc.md","startLine":2,"endLine":2});
        let check = |entries: Value, max: usize, mode: &str| {
            let mut f = frame(entries);
            f["maxBytes"] = json!(max);
            f["guidanceMode"] = json!(mode);
            if let Some(Request::Batch(c)) = request(f.to_string().as_bytes()) {
                c.limit(&c.entries[0].0)
            } else {
                None
            }
        };
        for mode in ["none", "compact", "full"] {
            assert_eq!(check(json!([whole]), 49152, mode), Some(16384));
            assert_eq!(check(json!([whole]), 1000, mode), Some(1000));
        }
        assert_eq!(check(json!([whole]), 49153, "none"), None);
        assert_eq!(check(json!([window]), 16384, "none"), Some(96 * 1024));
        assert_eq!(check(json!([window]), 16385, "none"), None);
        assert_eq!(check(json!([window]), 1000, "compact"), None);
        assert_eq!(check(json!([whole,{"label":"b"}]), 16385, "full"), None);
        let long = frame(json!([{"label":format!("{}/{}", "x".repeat(120), "y".repeat(120))}]));
        assert!(long.to_string().len() > super::super::REQUEST_CAP && accepts(long.clone()));
        assert!(
            request(
                format!("{}{}", long, " ".repeat(super::super::LABELLED_REQUEST_CAP)).as_bytes()
            )
            .is_none()
        );
    }
}
