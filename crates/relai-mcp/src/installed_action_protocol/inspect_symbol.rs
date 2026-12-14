//! Public Inspect symbol. The indexed worker owns the generation-checked SQL
//! transaction and its display records. This action owns the query plan,
//! per-source windows, first-occurrence merge, totals and public answer.
//! Rows cross the pipe as equality IDs only; no source text or path does.
use super::{ActionResult, VERSION};
use crate::frames::write_stdio_reply;
use relai_config_domain::config::trim;
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::HashSet,
    io::{BufRead, Read, Write},
};

const DENIED: &str = "NATIVE_INSPECT_SYMBOL_UNAVAILABLE";
const FRAME_MAX: u64 = 24 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Host {
    version: u8,
    request_id: String,
    readiness: Reply,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    ordinal: usize,
    observation: Observation,
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Observation {
    Failed,
    Source {
        generation: u64,
        definitions: Vec<u32>,
        definition_count: u64,
        references: Vec<u32>,
        reference_count: u64,
        call_count: u64,
    },
    Sealed,
}

#[derive(Default)]
struct Rows {
    seen: HashSet<u32>,
    selected: Vec<[usize; 2]>,
    total: u64,
}

impl Rows {
    fn add(
        &mut self,
        keys: &[u32],
        total: u64,
        source: usize,
        limit: usize,
        multi: bool,
        references: bool,
    ) -> Result<bool, &'static str> {
        if keys.len() as u64 != total.min(limit as u64) {
            return Err(DENIED);
        }
        self.total = self.total.checked_add(total).ok_or(DENIED)?;
        // A definition page exactly filling its window is truncated. For
        // references it takes overflow of the SQL window, not the 50-row
        // presentation cap. Each source contributes its own capped page.
        let mut truncated = if references {
            total > keys.len() as u64
        } else {
            keys.len() == limit
        };
        let cap = if references { limit.min(50) } else { limit };
        for (row, &key) in keys.iter().take(cap).enumerate() {
            if !multi || self.seen.insert(key) {
                if self.selected.len() == limit {
                    truncated = true;
                    break;
                }
                self.selected.push([source, row]);
            }
        }
        Ok(truncated)
    }
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    requested: &[u16],
    limit: usize,
    sources: usize,
) -> ActionResult {
    if !(1..=1000).contains(&limit) || sources == 0 {
        return Err(DENIED);
    }
    let raw = String::from_utf16_lossy(requested);
    let symbol = trim(&raw);
    if symbol.is_empty()
        || symbol.len() > 256
        || !(symbol.as_bytes()[0].is_ascii_alphabetic() || b"_$".contains(&symbol.as_bytes()[0]))
        || !symbol
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_$.:#-".contains(&c))
    {
        return Ok(json!({"ok":false,"workspace":alias,
            "invalid":if symbol.is_empty() {"empty"} else {"identifier"}}));
    }
    let simple = symbol
        .rsplit(['.', ':', '#', '-'])
        .find(|s| !s.is_empty())
        .ok_or(DENIED)?;
    let mut definitions = Rows::default();
    let mut references = Rows::default();
    let mut calls = 0_u64;
    let mut generations = Vec::new();
    let mut truncated = false;
    let mut first_hit = false;
    let multi = sources > 1;
    for ordinal in 0..=sources {
        let frame = json!({"version":VERSION,"requestId":id,"readinessRequest":{
            "ordinal":ordinal,"symbol":symbol,"simple":simple,"limit":limit}});
        if !write_stdio_reply(output, &frame, true).map_err(|_| DENIED)? {
            return Err(DENIED);
        }
        let mut bytes = Vec::new();
        let n = input
            .by_ref()
            .take(FRAME_MAX + 1)
            .read_until(b'\n', &mut bytes)
            .map_err(|_| DENIED)?;
        if n as u64 > FRAME_MAX || !bytes.ends_with(b"\n") {
            return Err(DENIED);
        }
        let reply: Host = serde_json::from_slice(&bytes).map_err(|_| DENIED)?;
        if reply.version != VERSION || reply.request_id != id || reply.readiness.ordinal != ordinal
        {
            return Err(DENIED);
        }
        let step = reply.readiness.observation;
        if ordinal == 0 && matches!(step, Observation::Failed) {
            return Ok(json!({"ok":false,"workspace":alias,"failed":true}));
        }
        if ordinal == sources {
            if !matches!(step, Observation::Sealed) {
                return Err(DENIED);
            }
            break;
        }
        let Observation::Source {
            generation,
            definitions: defs,
            definition_count,
            references: refs,
            reference_count,
            call_count,
        } = step
        else {
            return Err(DENIED);
        };
        if generation == 0 || call_count > reference_count {
            return Err(DENIED);
        }
        generations.push(generation);
        calls = calls.checked_add(call_count).ok_or(DENIED)?;
        if ordinal == 0 {
            first_hit = !defs.is_empty();
        }
        truncated |= definitions.add(&defs, definition_count, ordinal, limit, multi, false)?;
        truncated |= references.add(&refs, reference_count, ordinal, limit, multi, true)?;
    }
    let next = if first_hit {
        "Use action references or impact to trace structural callers, importers, and affected tests."
    } else {
        "No structural definition was recognized. Use related or relai_search for lexical evidence."
    };
    Ok(
        json!({"ok":true,"workspace":alias,"action":"symbol","index":generations,
        "symbol":if multi {raw.as_str()} else {symbol},
        "definitions":definitions.selected,"definitionCount":definitions.total,
        "references":references.selected,"referenceCount":references.total,
        "callCount":calls,"truncated":truncated,"next":next,
        "intelligence":{"mode":"native","primary":"relai-native","supporting":[],
            "authority":"repository-structural","fallbackUsed":false}}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::io::Cursor;

    fn source(defs: &[u32], refs: &[u32]) -> Value {
        json!({"kind":"source","generation":9,"definitions":defs,"definitionCount":defs.len(),
            "references":refs,"referenceCount":refs.len(),"callCount":refs.len()})
    }

    fn exercise(
        name: &str,
        limit: usize,
        sources: usize,
        rows: Vec<Value>,
    ) -> (ActionResult, Vec<Value>) {
        let mut input = Vec::new();
        for (ordinal, observation) in rows.into_iter().enumerate() {
            let packet = json!({"version":VERSION,"requestId":"job","readiness":{"ordinal":ordinal,"observation":observation}});
            input.extend(packet.to_string().bytes());
            input.push(b'\n');
        }
        let mut output = Vec::new();
        let result = run(
            &mut Cursor::new(input),
            &mut output,
            "job",
            "ws",
            &name.encode_utf16().collect::<Vec<_>>(),
            limit,
            sources,
        );
        let queries = output
            .split(|c| *c == b'\n')
            .filter(|row| !row.is_empty())
            .map(|row| serde_json::from_slice::<Value>(row).unwrap()["readinessRequest"].clone())
            .collect();
        (result, queries)
    }

    #[test]
    fn symbol_windows_and_trimmed_qualified_lookup() {
        let refs = (0..51).collect::<Vec<_>>();
        let (body, queries) = exercise(
            "  Class.$id# ",
            100,
            1,
            vec![source(&[42], &refs), json!({"kind":"sealed"})],
        );
        assert_eq!(
            queries[0],
            json!({"ordinal":0,"symbol":"Class.$id#","simple":"$id","limit":100})
        );
        let body = body.unwrap();
        assert_eq!(body["symbol"], "Class.$id#");
        assert_eq!(body["referenceCount"], 51);
        assert_eq!(body["references"].as_array().unwrap().len(), 50);
        assert_eq!(body["truncated"], false);
        assert_eq!(
            exercise("x", 1, 1, vec![source(&[0], &[]), json!({"kind":"sealed"})])
                .0
                .unwrap()["truncated"],
            true
        );
    }

    #[test]
    fn merge_preserves_first_source_advice_totals_and_first_occurrence() {
        let body = exercise(
            " name ",
            3,
            2,
            vec![
                source(&[], &[0, 0]),
                source(&[2, 2], &[3, 4, 5]),
                json!({"kind":"sealed"}),
            ],
        )
        .0
        .unwrap();
        assert_eq!(body["definitions"], json!([[1, 0]]));
        assert_eq!(body["references"], json!([[0, 0], [1, 0], [1, 1]]));
        assert_eq!(body["definitionCount"], 2);
        assert_eq!(body["referenceCount"], 5);
        assert_eq!(body["callCount"], 5);
        assert_eq!(body["truncated"], true);
        assert_eq!(body["symbol"], " name ");
        assert!(body["next"].as_str().unwrap().starts_with("No structural"));
    }

    #[test]
    fn invalid_query_never_observes_and_bad_pages_never_publish() {
        for name in [" ", "a/b", "1foo", "A.B z"] {
            let (body, queries) = exercise(name, 10, 1, vec![]);
            assert_eq!(body.unwrap()["ok"], false);
            assert!(queries.is_empty());
        }
        for (key, value) in [
            ("generation", json!(0)),
            ("definitionCount", json!(99)),
            ("callCount", json!(1)),
            ("path", json!("/other")),
        ] {
            let mut rows = source(&[], &[]);
            rows[key] = value;
            assert_eq!(
                exercise("x", 10, 1, vec![rows, json!({"kind":"sealed"})]).0,
                Err(DENIED)
            );
        }
        assert_eq!(exercise("x", 10, 1, vec![source(&[], &[])]).0, Err(DENIED));
        assert_eq!(
            exercise("x", 10, 2, vec![source(&[], &[]), json!({"kind":"sealed"})]).0,
            Err(DENIED)
        );
    }
}
