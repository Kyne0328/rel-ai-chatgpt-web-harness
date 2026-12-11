//! The parent already resolved the caller's outputRef to its owner-specific
//! spill and pinned fd 3. This wire adapter receives neither a path nor an
//! owner identity. It cannot resolve a reference to a different descriptor.
use super::{VERSION, display_workspace, endpoint};
use relai_read_action::{RetainedSelection, read_retained_output};
use serde::{Deserialize, Serialize};
use std::fs::File;

const RESPONSE_CAP: usize = 8 * 1024 * 1024;
const LEGACY_LINE_INPUT_CAP: u64 = 4 * 1024 * 1024;
const LEGACY_LINE_REPLY_CAP: usize = 1024 * 1024;
// Even the longest JSON escapes of this caller's legacy line result fit.
const _: () = assert!(6 * LEGACY_LINE_REPLY_CAP + 16 * 1024 < RESPONSE_CAP);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Control {
    version: u8,
    mode: String,
    workspace: String,
    output_ref: String,
    bytes: u64,
    max_bytes: usize,
    #[serde(default, deserialize_with = "endpoint")]
    byte_offset: Option<u64>,
    #[serde(default, deserialize_with = "endpoint")]
    start_line: Option<u64>,
    #[serde(default, deserialize_with = "endpoint")]
    end_line: Option<u64>,
}

impl Control {
    // The action itself validates descriptor access, file size/identity,
    // read budgets and public result semantics. Here validate the private
    // wire grammar: display names only, exact mode and normalized selection.
    fn selection(&self) -> Option<RetainedSelection> {
        if self.mode != "retainedOutput" || !display_workspace(&self.workspace) {
            return None;
        }
        let suffix = self.output_ref.strip_prefix("spill_")?;
        if !(20..=80).contains(&suffix.len())
            || !suffix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        {
            return None;
        }
        match (self.byte_offset, self.start_line, self.end_line) {
            (Some(offset @ 0..=9_007_199_254_740_991), None, None) => {
                Some(RetainedSelection::Bytes { offset })
            }
            (None, None, None) => Some(RetainedSelection::Lines {
                start: None,
                end: None,
            }),
            (None, Some(start @ 1..=10_000_000), end)
                if end.is_none_or(|end| (start..=10_000_000).contains(&end)) =>
            {
                Some(RetainedSelection::Lines {
                    start: Some(start),
                    end,
                })
            }
            _ => None,
        }
    }

    pub(super) fn version_if_well_formed(&self) -> Option<u8> {
        self.selection().map(|_| self.version)
    }

    pub(super) fn response(self, file: &File) -> Option<Vec<u8>> {
        let selection = self.selection()?;
        // The old helper's stdout budget is not the canonical backend's
        // Read budget. Preserve the compatibility pipe's limits here.
        if matches!(selection, RetainedSelection::Lines { .. })
            && (self.bytes > LEGACY_LINE_INPUT_CAP || self.max_bytes > LEGACY_LINE_REPLY_CAP)
        {
            return None;
        }
        let result = read_retained_output(
            file,
            &self.workspace,
            &self.output_ref,
            self.bytes,
            self.max_bytes,
            selection,
        )
        .ok()?;
        // The compatibility line cap above and the unchanged cursor cap
        // fit this wire. Do not clone the result through another Value.
        #[derive(Serialize)]
        struct Response {
            version: u8,
            result: serde_json::Value,
        }
        let mut bytes = serde_json::to_vec(&Response {
            version: VERSION,
            result,
        })
        .ok()?;
        if bytes.len() >= RESPONSE_CAP {
            return None;
        }
        bytes.push(b'\n');
        Some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Request, request};
    use serde_json::{Value, json};

    #[test]
    fn retained_control_accepts_only_named_normalized_selections() {
        let whole = json!({"version":6,"mode":"retainedOutput","workspace":"Example","outputRef":"spill_abcdefghijklmnopqrst","bytes":42,"maxBytes":1000});
        let accepts = |v: &Value| {
            matches!(
                request(v.to_string().as_bytes()),
                Some(Request::Retained(_))
            )
        };
        for extra in [
            json!({}),
            json!({"byteOffset":0}),
            json!({"startLine":2}),
            json!({"startLine":1,"endLine":5}),
        ] {
            let mut v = whole.clone();
            v.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            assert!(accepts(&v));
        }
        for extra in [
            json!({"version":5}),
            json!({"startLine":null}),
            json!({"endLine":2}),
            json!({"byteOffset":1,"startLine":1}),
            json!({"endLine":2,"startLine":3}),
            json!({"byteOffset":9_007_199_254_740_992u64}),
            json!({"startLine":0}),
            json!({"owner":"principal"}),
            json!({"file":"/tmp/path"}),
            json!({"workspace":"/tmp/path"}),
            json!({"outputRef":"spill_../../../../file.log"}),
        ] {
            let mut v = whole.clone();
            v.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            assert!(!accepts(&v));
        }
        let duplicate = whole
            .to_string()
            .replace("\"bytes\":42", "\"bytes\":42,\"bytes\":41");
        assert!(request(duplicate.as_bytes()).is_none());
    }
}
