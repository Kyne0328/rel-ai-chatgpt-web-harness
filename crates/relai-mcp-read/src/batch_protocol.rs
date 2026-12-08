//! Each input slot is inherited at a fixed offset from fd 3 and was selected
//! independently of its display label. No stage here resolves or opens a path.
use super::{
    FD, display_workspace, endpoint, inherited_readonly, named, ordinary_frame, ordinary_limit,
};
use serde::Deserialize;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

const RESPONSE_CAP: usize = 1024 * 1024;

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
        ordinary_limit(
            &e.label,
            e.start_line,
            e.end_line,
            &self.guidance_mode,
            self.max_bytes,
        )
    }

    pub(super) fn version_if_well_formed(&self) -> Option<u8> {
        if self.mode != "ordinaryBatch"
            || !display_workspace(&self.workspace)
            || !(2..=4).contains(&self.entries.len())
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
        let result = relai_read_action::call_installed_descriptor_batch(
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
    fn admits_only_two_to_four_distinct_named_file_selections() {
        let full = json!({"label":"src/a.md"});
        let window = json!({"label":"src/b.md","startLine":1,"endLine":256});
        let valid = frame(json!([window, full]));
        assert!(accepts(valid.clone()));
        for invalid in [
            json!([full]),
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
}
