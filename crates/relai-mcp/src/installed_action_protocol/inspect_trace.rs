//! Public Trace over a single admitted graph transaction. Host rows stay
//! opaque: only equality IDs and the matching input for two columns cross
//! the Inspect turn. No command, file read, or nested public action here.
use super::{ActionResult, VERSION, inspect_hover::read_observation, inspect_symbol::identifier};
use crate::frames::write_stdio_reply;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::HashSet,
    io::{BufRead, Write},
};

const DENIED: &str = "NATIVE_INSPECT_TRACE_UNAVAILABLE";
const FIELDS: [&str; 10] = [
    "definitions",
    "references",
    "indirectImpact",
    "affectedTests",
    "importEdges",
    "relatedSymbols",
    "directCallers",
    "importers",
    "uiSurfaces",
    "registrationSurfaces",
];

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Observation {
    Failed,
    Source {
        source: usize,
        generation: u64,
        counts: [usize; 6],
        impacted: u64,
        truncated: bool,
        learned: usize,
    },
    Rows {
        column: usize,
        offset: usize,
        cells: Vec<(u32, u32, String)>,
    },
    Sealed,
}

#[derive(Default)]
struct Selection {
    seen: HashSet<u32>,
    rows: Vec<[usize; 2]>,
}

impl Selection {
    fn include(&mut self, key: u32, slot: [usize; 2], multi: bool, limit: usize) -> bool {
        if !multi || self.seen.insert(key) {
            if self.rows.len() == limit {
                return true;
            }
            self.rows.push(slot);
        }
        false
    }
}

// Multi-source Trace first caps each source's ordered recommendations,
// then merges paths in source order. The first cap alone is not truncation.
fn merge_names(
    output: &mut Vec<u32>,
    seen: &mut HashSet<u32>,
    names: impl Iterator<Item = u32>,
    limit: usize,
) -> bool {
    for path in names {
        if seen.insert(path) {
            if output.len() == limit {
                return true;
            }
            output.push(path);
        }
    }
    false
}

fn label(raw: &str) -> Result<String, &'static str> {
    let bytes = STANDARD.decode(raw).map_err(|_| DENIED)?;
    if bytes.len() > 2 * 8192 || !bytes.len().is_multiple_of(2) {
        return Err(DENIED);
    }
    let units = bytes
        .chunks_exact(2)
        .map(|p| u16::from_le_bytes([p[0], p[1]]))
        .collect::<Vec<_>>();
    Ok(String::from_utf16_lossy(&units))
}

fn surfaces(path: &str) -> (bool, bool) {
    // Stock expressions are ASCII-insensitive: a whole UI directory or
    // basename, versus registration fragments anywhere within a path.
    let value = path.to_ascii_lowercase();
    let ui = value.split('/').any(|part| {
        matches!(
            part,
            "ui" | "electron"
                | "public"
                | "renderer"
                | "component"
                | "components"
                | "feature"
                | "features"
        )
    });
    let registration = [
        "registry",
        "schema",
        "handlers",
        "tools",
        "route",
        "mcpserver",
        "http",
    ]
    .iter()
    .any(|part| value.contains(*part));
    (ui, registration)
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    requested: &[u16],
    limit: usize,
    sources: usize,
    depth: usize,
) -> ActionResult {
    if !(1..=1000).contains(&limit) || !(1..=8).contains(&depth) || sources == 0 {
        return Err(DENIED);
    }
    let raw = String::from_utf16_lossy(requested);
    let (symbol, simple) = match identifier(&raw) {
        Ok(pair) => pair,
        Err(invalid) => return Ok(json!({"ok":false,"workspace":alias,"invalid":invalid})),
    };
    let mut ordinal = 0;
    let mut observe = || -> Result<Observation, &'static str> {
        let request = if ordinal == 0 {
            json!({"ordinal":ordinal,"symbol":symbol,"simple":simple,"limit":limit,"depth":depth})
        } else {
            json!({"ordinal":ordinal})
        };
        let message = json!({"version":VERSION,"requestId":id,"readinessRequest":request});
        if !write_stdio_reply(output, &message, true).map_err(|_| DENIED)? {
            return Err(DENIED);
        }
        let step = read_observation(input, id, ordinal)?;
        ordinal += 1;
        Ok(step)
    };
    let mut index = Vec::new();
    let mut last = 0;
    let multi = sources > 1;
    let mut learned = 0;
    let mut truncated = false;
    let mut selections: [Selection; 10] = Default::default();
    let mut definition_paths = Vec::new();
    let mut seen_definitions = HashSet::new();
    let mut order = Vec::new();
    let mut seen_order = HashSet::new();
    let (mut definitions, mut calls, mut imports, mut affected) = (0usize, 0usize, 0usize, 0usize);
    let mut impact_total = 0u64;
    loop {
        let step = observe()?;
        if matches!(step, Observation::Failed) && index.is_empty() {
            return Ok(json!({"ok":false,"workspace":alias,"failed":true}));
        }
        if matches!(step, Observation::Sealed) && !index.is_empty() {
            break;
        }
        let Observation::Source {
            source,
            generation,
            counts,
            impacted,
            truncated: partial,
            learned: local_learned,
        } = step
        else {
            return Err(DENIED);
        };
        if source <= last
            || source > sources
            || generation == 0
            || counts.iter().any(|&n| n > limit)
            || impacted == 0
            || counts[2] as u64 != impacted.min(limit as u64)
            || (impacted > limit as u64 && !partial)
            || local_learned > 8
        {
            return Err(DENIED);
        }
        let page = index.len();
        index.push((source, generation));
        last = source;
        if !multi {
            learned = local_learned;
        }
        truncated |= partial;
        definitions += counts[0];
        affected += counts[3];
        impact_total = impact_total.checked_add(impacted).ok_or(DENIED)?;
        let mut priority = Vec::new();
        let mut local_seen = HashSet::new();
        for (column, count) in counts.into_iter().enumerate() {
            let mut row = 0;
            while row < count {
                let Observation::Rows {
                    column: field,
                    offset,
                    cells,
                } = observe()?
                else {
                    return Err(DENIED);
                };
                if field != column
                    || offset != row
                    || cells.is_empty()
                    || cells.len() > 64
                    || cells.len() > count - row
                {
                    return Err(DENIED);
                }
                for (key, path, encoded) in cells {
                    if key == 0
                        || (column < 4) != (path != 0)
                        || (column == 3 && key != path)
                        || (!matches!(column, 1 | 2) && !encoded.is_empty())
                    {
                        return Err(DENIED);
                    }
                    let slot = [page, row];
                    row += 1;
                    truncated |= selections[column].include(key, slot, multi, limit);
                    let mut recommend = false;
                    match column {
                        0 => {
                            recommend = true;
                            truncated |= merge_names(
                                &mut definition_paths,
                                &mut seen_definitions,
                                std::iter::once(path),
                                limit,
                            );
                        }
                        1 => match label(&encoded)?.as_str() {
                            "call" => {
                                calls += 1;
                                recommend = true;
                                truncated |= selections[6].include(key, slot, multi, limit);
                            }
                            "import" => {
                                imports += 1;
                                truncated |= selections[7].include(key, slot, multi, limit);
                            }
                            _ => {}
                        },
                        2 => {
                            let (ui, registration) = surfaces(&label(&encoded)?);
                            if ui {
                                truncated |= selections[8].include(key, slot, multi, limit);
                            }
                            if registration {
                                recommend = true;
                                truncated |= selections[9].include(key, slot, multi, limit);
                            }
                        }
                        3 => recommend = true,
                        _ => {}
                    }
                    if recommend && priority.len() < limit && local_seen.insert(path) {
                        priority.push(path);
                    }
                }
            }
        }
        truncated |= merge_names(&mut order, &mut seen_order, priority.into_iter(), limit);
    }
    let mut body = json!({"ok":true,"workspace":alias,"action":"trace","index":index,
        "symbol":if multi {raw.as_str()} else {symbol},"definitionPaths":definition_paths,
        "recommendedReadOrder":order,"learned":learned,
        "summary":{"definitions":definitions,"directCalls":calls,"imports":imports,
            "impactedPaths":impact_total,"affectedTests":affected},
        "truncated":truncated,
        "next":"Read recommendedReadOrder in sequence; validate affectedTests after the final mutation.",
        "intelligence":super::inspect_hover::evidence("relai-native",Vec::new(),false,false,None)});
    for (name, selected) in FIELDS.into_iter().zip(selections) {
        body[name] = json!(selected.rows);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::io::Cursor;

    fn b(label: &str) -> String {
        STANDARD.encode(
            label
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>(),
        )
    }
    fn exercise(
        name: &str,
        limit: usize,
        sources: usize,
        frames: Vec<Value>,
    ) -> (ActionResult, Vec<Value>) {
        let mut input = Vec::new();
        for (ordinal, observation) in frames.into_iter().enumerate() {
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
            3,
        );
        let requests = output
            .split(|c| *c == b'\n')
            .filter(|v| !v.is_empty())
            .map(|v| serde_json::from_slice::<Value>(v).unwrap()["readinessRequest"].clone())
            .collect();
        (result, requests)
    }
    fn page(source: usize, base: u32) -> Vec<Value> {
        vec![
            json!({"kind":"source","source":source,"generation":9,"counts":[2,3,3,1,1,1],
              "impacted":3,"truncated":false,"learned":1}),
            json!({"kind":"rows","column":0,"offset":0,"cells":[[10,base,""],[11,base,""]]}),
            json!({"kind":"rows","column":1,"offset":0,"cells":[[12,base+1,b("call")],[13,base+2,b("import")]]}),
            json!({"kind":"rows","column":1,"offset":2,"cells":[[14,base+3,b("usage")]]}),
            json!({"kind":"rows","column":2,"offset":0,"cells":[[15,base,b("notui/def.js")],[16,base+4,b("source:2/Components/ROUTE.ts")],[17,base+5,b("test/icon.js")]]}),
            json!({"kind":"rows","column":3,"offset":0,"cells":[[base+5,base+5,""]]}),
            json!({"kind":"rows","column":4,"offset":0,"cells":[[18,0,""]]}),
            json!({"kind":"rows","column":5,"offset":0,"cells":[[19,0,""]]}),
        ]
    }

    #[test]
    fn scoped_order_surface_rules_and_independent_totals() {
        let mut frames = page(1, 20);
        frames.push(json!({"kind":"sealed"}));
        let (answer, requests) = exercise("  X.target ", 4, 1, frames.clone());
        let answer = answer.unwrap();
        assert_eq!(
            requests[0],
            json!({"ordinal":0,"symbol":"X.target","simple":"target","limit":4,"depth":3})
        );
        assert_eq!(answer["symbol"], "X.target");
        assert_eq!(
            answer["summary"],
            json!({"definitions":2,"directCalls":1,"imports":1,"impactedPaths":3,"affectedTests":1})
        );
        assert_eq!(answer["definitionPaths"], json!([20]));
        assert_eq!(answer["recommendedReadOrder"], json!([20, 21, 24, 25]));
        assert_eq!(answer["directCallers"], json!([[0, 0]]));
        assert_eq!(answer["importers"], json!([[0, 1]]));
        assert_eq!(answer["registrationSurfaces"], json!([[0, 1]]));
        assert_eq!(answer["uiSurfaces"], json!([[0, 1]]));
        assert_eq!(answer["learned"], 1);
        let capped = exercise("X.target", 3, 1, frames).0.unwrap();
        assert_eq!(capped["truncated"], false);
        assert_eq!(capped["recommendedReadOrder"], json!([20, 21, 24]));
        assert_eq!(surfaces("notfeatures/HTTPClient.js"), (false, true));
        assert_eq!(surfaces("ui/Component.ts"), (true, false));
    }

    #[test]
    fn multi_source_skipped_seed_qualified_order_and_merge_truncation() {
        let mut frames = page(2, 20);
        frames.extend(page(3, 30));
        frames.push(json!({"kind":"sealed"}));
        let body = exercise(" A ", 4, 3, frames).0.unwrap();
        assert_eq!(body["symbol"], " A ");
        assert_eq!(body["index"], json!([[2, 9], [3, 9]]));
        assert_eq!(body["definitions"], json!([[0, 0], [0, 1]]));
        assert_eq!(body["summary"]["definitions"], 4);
        assert_eq!(body["definitionPaths"], json!([20, 30]));
        assert_eq!(body["truncated"], true);
        assert_eq!(body["learned"], 0);
    }

    #[test]
    fn no_lookup_on_invalid_identifier_and_fail_closed_incomplete_or_repeated_pages() {
        let (bad, requests) = exercise("bad!", 4, 1, Vec::new());
        assert!(requests.is_empty());
        assert_eq!(bad.unwrap()["invalid"], "identifier");
        assert_eq!(
            exercise("target", 4, 1, vec![json!({"kind":"failed"})])
                .0
                .unwrap()["failed"],
            true
        );
        assert!(exercise("target", 4, 1, page(1, 20)).0.is_err());
        let mut repeated = page(1, 20);
        repeated.extend(page(1, 30));
        repeated.push(json!({"kind":"sealed"}));
        assert!(exercise("target", 4, 2, repeated).0.is_err());
        for (index, field, value) in [
            (0, "generation", 0),
            (0, "source", 2),
            (1, "column", 1),
            (3, "offset", 0),
        ] {
            let mut frames = page(1, 20);
            frames[index][field] = json!(value);
            frames.push(json!({"kind":"sealed"}));
            assert!(exercise("target", 4, 1, frames).0.is_err());
        }
    }
}
