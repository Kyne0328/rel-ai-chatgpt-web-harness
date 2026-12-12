//! Diagnostics syntax and first-occurrence selection. A line may match more
//! than one syntax; order (including the optional first severity) matters.
use super::DENIED;
use regress::Regex;
use relai_config_domain::config::trim;
use relai_diagnostics_presentation::{Decision, KeyHint, Selector};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::LazyLock};

static LINES: LazyLock<[Regex; 3]> = LazyLock::new(|| {
    [
    Regex::with_flags(
        r"^(.*?)[(:](\d+)[,:](\d+)\)?\s*[-:]\s*(error|warning|warn|info)?\s*([A-Za-z]+\d+)?\s*[:-]?\s*(.+)$", "i"
    ).expect("compiler diagnostic"),
    Regex::with_flags(
        r"^(.*?):(\d+):(\d+):\s*(error|warning|note|info):\s*(.+?)(?:\s+\[([^\]]+)\])?$", "i"
    ).expect("located diagnostic"),
    Regex::new(r"^(.+?):(\d+):(\d+)\s+([A-Z]\d+)\s+(.+)$").expect("lint diagnostic"),
]
});

fn source(command: &str) -> &'static str {
    let text = command.to_lowercase();
    for name in [
        "typescript",
        "eslint",
        "mypy",
        "pyright",
        "ruff",
        "dart",
        "flutter",
        "clippy",
        "cargo",
        "go",
        "javac",
        "gradle",
    ] {
        if text.contains(name) {
            return name;
        }
    }
    if text.contains("tsc") {
        "typescript"
    } else if text.contains("analyze") {
        "analyzer"
    } else {
        "command"
    }
}

// This is a display path, not filesystem admission. In particular, never open
// or canonicalize a command's output or interpret a relative path as an input.
fn normalize_path(text: &str, root: &str) -> String {
    let text = trim(text);
    let text = text.strip_prefix(['\'', '"']).unwrap_or(text);
    let text = text.strip_suffix(['\'', '"']).unwrap_or(text);
    if !text.starts_with('/') {
        let text = text.replace('\\', "/");
        return text.strip_prefix("./").unwrap_or(&text).to_owned();
    }
    fn components(value: &str) -> Vec<&str> {
        let mut parts = Vec::new();
        for part in value.split('/') {
            match part {
                "" | "." => (),
                ".." => {
                    parts.pop();
                }
                _ => parts.push(part),
            }
        }
        parts
    }
    let from = components(root);
    let to = components(text);
    let shared = from.iter().zip(&to).take_while(|(l, r)| l == r).count();
    let mut relative = vec![".."; from.len() - shared];
    relative.extend_from_slice(&to[shared..]);
    relative.join("/")
}

pub(super) struct Projection {
    selector: Selector,
    keys: BTreeMap<u32, Vec<u16>>,
    count: u32,
    limit: usize,
}

impl Projection {
    pub(super) fn new(limit: usize) -> Result<Self, &'static str> {
        let selector = Selector::new(limit).ok_or(DENIED)?;
        Ok(Self {
            selector,
            keys: BTreeMap::new(),
            count: 0,
            limit,
        })
    }

    fn select(&mut self, key: Vec<u16>) -> Result<bool, &'static str> {
        let mut hash = Sha256::new();
        for word in &key {
            hash.update(word.to_le_bytes());
        }
        let hint = KeyHint {
            fingerprint: hash.finalize().into(),
            units: key.len() as u64,
        };
        let mut decision = self.selector.offer(hint).ok_or(DENIED)?;
        loop {
            match decision {
                Decision::Selected(index) => {
                    self.keys.insert(index, key);
                    return Ok(true);
                }
                Decision::Full | Decision::Duplicate { .. } => return Ok(false),
                Decision::Compare(request) => {
                    let earlier = self.keys.get(&request.earlier).ok_or(DENIED)?;
                    let start = request.offset as usize;
                    let range = start..start + request.units as usize;
                    decision = self
                        .selector
                        .compare(
                            request,
                            earlier.get(range.clone()).ok_or(DENIED)?,
                            key.get(range).ok_or(DENIED)?,
                        )
                        .ok_or(DENIED)?;
                }
            }
        }
    }

    // Stream the two captured outputs, not an unbounded joined buffer.
    pub(super) fn unit(
        &mut self,
        root: &str,
        command: &str,
        stdout: &str,
        stderr: &str,
    ) -> Result<(u32, Vec<Value>), &'static str> {
        let source = source(command);
        let mut results = Vec::new();
        let start = self.count;
        for line in stdout
            .split('\n')
            .chain(stderr.split('\n'))
            .map(trim)
            .filter(|s| !s.is_empty())
        {
            let Some((id, matches)) = LINES
                .iter()
                .enumerate()
                .find_map(|(id, regex)| regex.find(line).map(|m| (id, m)))
            else {
                continue;
            };
            self.count = self.count.checked_add(1).ok_or(DENIED)?;
            if self.keys.len() == self.limit {
                continue;
            }
            let field = |index| {
                matches
                    .group(index)
                    .and_then(|range| line.get(range))
                    .unwrap_or("")
            };
            let path = normalize_path(field(1), root);
            let line_number = field(2).parse::<f64>().map_err(|_| DENIED)?;
            let column = field(3).parse::<f64>().map_err(|_| DENIED)?;
            let severity = match field(4).to_ascii_lowercase().as_str() {
                "warn" | "warning" => "warning",
                "note" | "info" => "info",
                _ => "error",
            };
            let (code, message) = match id {
                0 => (field(5), field(6)),
                1 => (field(6), field(5)),
                _ => (field(4), field(5)),
            };
            let mut key: Vec<_> = format!("{path}:{line_number}:{column}:{code}:")
                .encode_utf16()
                .collect();
            let mut words: Vec<_> = message.encode_utf16().take(2000).collect();
            key.extend_from_slice(&words);
            if !self.select(key)? {
                continue;
            }
            // JS slice(0,2000) may end at an unmatched high surrogate.
            // Keep its exact UTF-16 unit out of the JSON string and have the
            // transport append just that unit after validating the shape.
            let tail = if words
                .last()
                .is_some_and(|last| (0xd800..=0xdbff).contains(last))
            {
                words.pop()
            } else {
                None
            };
            let message = String::from_utf16(&words).map_err(|_| DENIED)?;
            let mut row = json!({"path":path,"line":line_number,"column":column,
                                 "severity":severity,"code":code,"message":message,"source":source});
            if let Some(word) = tail {
                row["messageTail"] = json!(word);
            }
            results.push(row);
        }
        Ok((self.count - start, results))
    }

    pub(super) fn finish(self) -> Result<(u32, bool), &'static str> {
        let result = self.selector.finish(self.count).ok_or(DENIED)?;
        Ok((result.diagnostic_count, result.truncated))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_ordinal_and_command_counts_even_with_collision_or_limit() {
        let mut projection = Projection::new(2).unwrap();
        let (count, rows) = projection
            .unit(
                "/workspace",
                "tsc",
                "src/a.ts(7,3): warning TS100: café\nsrc/a.ts(7,3): error TS100: café",
                "/workspace/src/b.ts:1:2 E123 lint",
            )
            .unwrap();
        assert_eq!((count, rows.len()), (3, 2));
        assert_eq!(rows[0]["path"], "src/a.ts");
        assert_eq!(rows[0]["severity"], "warning");
        assert_eq!(rows[0]["message"], "café");
        assert_eq!(rows[1]["path"], "src/b.ts");
        assert_eq!(rows[1]["code"], "E123");
        assert_eq!(
            projection
                .unit(
                    "/workspace",
                    "cargo clippy",
                    "c.rs(1,1): error E11: next",
                    ""
                )
                .unwrap(),
            (1, vec![])
        );
        assert_eq!(projection.finish().unwrap(), (4, true));
    }

    #[test]
    fn same_utf16_prefix_is_a_duplicate_and_split_surrogate_is_preserved() {
        let mut projection = Projection::new(5000).unwrap();
        let line = format!("a(1,1): error TS1: {}😀", "x".repeat(1999));
        let (count, rows) = projection.unit("/ws", "node", &line, &line).unwrap();
        assert_eq!((count, rows.len()), (2, 1));
        assert_eq!(rows[0]["messageTail"], 0xd83d);
        assert_eq!(projection.finish().unwrap(), (2, true));
    }

    #[test]
    fn reported_paths_are_never_opened() {
        assert_eq!(
            normalize_path("\"/other/../old/source.ts\"", "/w/current"),
            "../../old/source.ts"
        );
        assert_eq!(
            normalize_path(".\\nested\\source.ts", "/w/current"),
            "nested/source.ts"
        );
    }
}
