//! Public Inspect Impact. The shared graph transaction still resolves safe
//! paths and walks importers. It exposes bounded, source-qualified indexed
//! rows, not a public answer. This owner chooses the query bounds, validates
//! generation and page geometry, selects calls, merges each result window,
//! and decides counts, truncation and advice.
use super::{ActionResult, VERSION, inspect_hover, inspect_symbol};
use crate::frames::write_stdio_reply;
use relai_config_domain::config::trim;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    io::{BufRead, Write},
};

const DENIED: &str = "NATIVE_INSPECT_IMPACT_UNAVAILABLE";
const BLOCK: usize = 512;

pub(super) struct Plan<'a> {
    pub alias: &'a str,
    pub symbol: Option<&'a [u16]>,
    pub limit: usize,
    pub sources: usize,
    pub depth: usize,
    pub paths: usize,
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
        source: usize,
        generation: u64,
        counts: [usize; 6],
        reference_count: u64,
        impacted_path_count: u64,
        learned_count: usize,
    },
    Rows {
        ids: Vec<u32>,
        roles: Vec<String>,
    },
    Sealed,
}

#[derive(Default)]
struct Window {
    ids: HashSet<u32>,
    slots: Vec<[usize; 2]>,
}

impl Window {
    fn add(&mut self, key: u32, slot: [usize; 2], multi: bool, limit: usize) -> bool {
        if multi && !self.ids.insert(key) {
            return false;
        }
        if multi && self.slots.len() == limit {
            return true;
        }
        self.slots.push(slot);
        false
    }
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    plan: Plan<'_>,
) -> ActionResult {
    let Plan {
        alias,
        symbol,
        limit,
        sources,
        depth,
        paths,
    } = plan;
    if !(1..=1000).contains(&limit) || sources == 0 || !(1..=8).contains(&depth) || paths > 100 {
        return Err(DENIED);
    }
    let original = String::from_utf16_lossy(symbol.unwrap_or_default());
    let symbol = trim(&original);
    if (symbol.is_empty() && paths == 0)
        || (!symbol.is_empty() && !inspect_symbol::valid_symbol(symbol))
    {
        return Ok(
            json!({"ok":false,"workspace":alias,"invalid":if symbol.is_empty() {"empty"} else {"identifier"}}),
        );
    }

    let mut ordinal = 0usize;
    let mut exchange = || -> Result<Observation, &'static str> {
        // Only ordinal zero issues an indexed query. Later turns advance
        // through immutable slots, never a second observation or a path.
        let request = if ordinal == 0 {
            json!({"ordinal":0,"symbol":symbol,"limit":limit,"depth":depth,"pathCount":paths})
        } else {
            json!({"ordinal":ordinal})
        };
        let frame = json!({"version":VERSION,"requestId":id,"readinessRequest":request});
        if !write_stdio_reply(output, &frame, true).map_err(|_| DENIED)? {
            return Err(DENIED);
        }
        let value = inspect_hover::read_observation(input, id, ordinal).map_err(|_| DENIED)?;
        ordinal = ordinal.checked_add(1).ok_or(DENIED)?;
        Ok(value)
    };

    let multi = sources > 1;
    let mut seen = HashSet::new();
    let mut index: Vec<(usize, u64)> = Vec::new();
    let mut fields: [Window; 6] = std::array::from_fn(|_| Window::default());
    let mut calls = Window::default();
    let mut references = 0u64;
    let mut impacted = 0u64;
    let mut learned = 0;
    let mut truncated = false;
    let mut first_tests = false;
    loop {
        let (source, generation, counts, reference_count, impacted_path_count, learned_count) =
            match exchange()? {
                Observation::Failed if index.is_empty() => {
                    return Ok(json!({"ok":false,"workspace":alias,"failed":true}));
                }
                Observation::Sealed if !index.is_empty() => break,
                Observation::Source {
                    source,
                    generation,
                    counts,
                    reference_count,
                    impacted_path_count,
                    learned_count,
                } => (
                    source,
                    generation,
                    counts,
                    reference_count,
                    impacted_path_count,
                    learned_count,
                ),
                _ => return Err(DENIED),
            };
        // Symbol queries can skip sources without a recognized seed.
        // Path-only queries preserve first-requested, not numeric, order.
        if source == 0
            || source > sources
            || !seen.insert(source)
            || generation == 0
            || (!symbol.is_empty() && index.last().is_some_and(|(old, _)| *old >= source))
            || (symbol.is_empty()
                && (index.len() >= paths || counts[0] != 0 || reference_count != 0))
            || learned_count > 8
            || counts[0] > limit
            || counts[1] as u64 != reference_count.min(limit as u64)
            || counts[2] == 0
            || counts[2] > limit + paths
            || counts[2] as u64 > impacted_path_count
            || counts[3] as u64 != impacted_path_count.min(limit as u64)
            || counts[4] > counts[3]
            || counts[5] > limit
        {
            return Err(DENIED);
        }
        if index.is_empty() {
            first_tests = counts[4] > 0;
        }
        if !multi {
            learned = learned_count;
        }
        references = references.checked_add(reference_count).ok_or(DENIED)?;
        impacted = impacted.checked_add(impacted_path_count).ok_or(DENIED)?;
        truncated |= reference_count > limit as u64 || impacted_path_count > limit as u64;
        let page = index.len();
        index.push((source, generation));
        for (field, n) in counts.into_iter().enumerate() {
            for start in (0..n).step_by(BLOCK) {
                let Observation::Rows { ids, roles } = exchange()? else {
                    return Err(DENIED);
                };
                if ids.len() != (n - start).min(BLOCK)
                    || roles.len() != if field == 1 { ids.len() } else { 0 }
                {
                    return Err(DENIED);
                }
                for (offset, key) in ids.into_iter().enumerate() {
                    let slot = [page, start + offset];
                    truncated |= fields[field].add(key, slot, multi, limit);
                    if field == 1 && roles[offset] == "call" {
                        truncated |= calls.add(key, slot, multi, limit);
                    }
                }
            }
        }
    }
    let [
        definitions,
        reference_rows,
        seeds,
        impacted_rows,
        tests,
        edges,
    ] = fields;
    let mut result = json!({"ok":true,"workspace":alias,"action":"impact","index":index,
      "definitions":definitions.slots,"references":reference_rows.slots,"referenceCount":references,
      "calls":calls.slots,"seeds":seeds.slots,"maxDepth":depth,"impactedPaths":impacted_rows.slots,
      "impactedPathCount":impacted,"affectedTests":tests.slots,"importEdges":edges.slots,
      "truncated":truncated,"learnedCount":learned,
      "next":if first_tests {"Run the listed tests or relai_validate checks after the final mutation."}
        else {"No directly connected test file was identified; use diagnostics to review available validation commands."},
      "intelligence":inspect_hover::evidence("relai-native",Vec::new(),false,false,None)
    });
    let echo = if multi { original.as_str() } else { symbol };
    if !echo.is_empty() {
        result["symbol"] = Value::from(echo);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn answer(plan: Plan<'_>, steps: Vec<Value>) -> ActionResult {
        let mut wire = Vec::new();
        for (ordinal, observation) in steps.into_iter().enumerate() {
            let frame = json!({"version":VERSION,"requestId":"r","readiness":{"ordinal":ordinal,"observation":observation}});
            writeln!(wire, "{frame}").unwrap();
        }
        run(&mut Cursor::new(wire), &mut Vec::new(), "r", plan)
    }

    fn rows(ids: &[u32]) -> Value {
        json!({"kind":"rows","ids":ids,"roles":[]})
    }

    fn paths(source: usize, key: u32) -> Vec<Value> {
        vec![
            json!({"kind":"source","source":source,"generation":17,"counts":[0,0,1,1,0,0],
            "referenceCount":0,"impactedPathCount":1,"learnedCount":1}),
            rows(&[key]),
            rows(&[key]),
        ]
    }

    fn plan() -> Plan<'static> {
        Plan {
            alias: "app",
            symbol: None,
            limit: 1,
            sources: 2,
            depth: 2,
            paths: 2,
        }
    }

    #[test]
    fn requested_order_and_independent_caps_survive_source_dedup() {
        let answer_for = |key| {
            let mut steps = paths(2, 40);
            steps.extend(paths(1, key));
            steps.push(json!({"kind":"sealed"}));
            answer(plan(), steps).unwrap()
        };
        let distinct = answer_for(41);
        assert_eq!(distinct["index"], json!([[2, 17], [1, 17]]));
        assert_eq!(distinct["impactedPathCount"], 2);
        assert_eq!(distinct["maxDepth"], 2);
        assert_eq!(distinct["impactedPaths"], json!([[0, 0]]));
        assert_eq!(distinct["seeds"], json!([[0, 0]]));
        assert_eq!(distinct["learnedCount"], 0);
        assert_eq!(distinct["truncated"], true);
        assert_eq!(answer_for(40)["truncated"], false);
        assert!(distinct.get("symbol").is_none());
    }

    #[test]
    fn structural_roles_counts_tests_and_advice_are_owned_by_the_action() {
        let name: Vec<_> = " Tool.run ".encode_utf16().collect();
        let body = answer(
            Plan {
                symbol: Some(&name),
                paths: 0,
                sources: 1,
                limit: 3,
                ..plan()
            },
            vec![
                json!({"kind":"source","source":1,"generation":9,"counts":[1,3,1,2,1,1],
              "referenceCount":5,"impactedPathCount":2,"learnedCount":2}),
                rows(&[1]),
                json!({"kind":"rows","ids":[2,3,4],"roles":["import","call","usage"]}),
                rows(&[5]),
                rows(&[6, 7]),
                rows(&[8]),
                rows(&[9]),
                json!({"kind":"sealed"}),
            ],
        )
        .unwrap();
        assert_eq!(body["symbol"], "Tool.run");
        assert_eq!(body["calls"], json!([[0, 1]]));
        assert_eq!(body["maxDepth"], 2);
        assert_eq!(body["referenceCount"], 5);
        assert_eq!(body["truncated"], true);
        assert_eq!(body["affectedTests"], json!([[0, 0]]));
        assert_eq!(body["learnedCount"], 2);
        assert!(
            body["next"]
                .as_str()
                .unwrap()
                .starts_with("Run the listed tests")
        );
    }

    #[test]
    fn absent_seed_bad_identity_and_incomplete_rows_do_not_disclose_slots() {
        let missing = answer(plan(), vec![json!({"kind":"failed"})]).unwrap();
        assert_eq!(missing, json!({"ok":false,"workspace":"app","failed":true}));
        let mut repeats = paths(1, 1);
        repeats.extend(paths(1, 1));
        repeats.push(json!({"kind":"sealed"}));
        assert!(answer(plan(), repeats).is_err());
        for field in ["source", "generation", "impactedPathCount"] {
            let mut steps = paths(1, 1);
            steps[0][field] = json!(0);
            steps.push(json!({"kind":"sealed"}));
            assert!(answer(plan(), steps).is_err());
        }
        assert!(answer(plan(), paths(1, 2)).is_err());
        assert!(
            answer(
                Plan {
                    paths: 101,
                    ..plan()
                },
                vec![]
            )
            .is_err()
        );
        assert!(answer(Plan { depth: 9, ..plan() }, vec![]).is_err());
        assert_eq!(
            answer(Plan { paths: 0, ..plan() }, vec![]).unwrap()["invalid"],
            "empty"
        );
    }

    #[test]
    fn uncapped_seed_inventory_and_bounded_test_projection_match_single_source() {
        let answer = answer(
            Plan {
                sources: 1,
                ..plan()
            },
            vec![
                json!({"kind":"source","source":1,"generation":1,"counts":[0,0,2,1,1,0],
              "referenceCount":0,"impactedPathCount":2,"learnedCount":0}),
                rows(&[1, 2]),
                rows(&[3]),
                rows(&[4]),
                json!({"kind":"sealed"}),
            ],
        )
        .unwrap();
        assert_eq!(answer["seeds"], json!([[0, 0], [0, 1]]));
        assert_eq!(answer["truncated"], true);
        assert_eq!(answer["affectedTests"], json!([[0, 0]]));
    }
}
