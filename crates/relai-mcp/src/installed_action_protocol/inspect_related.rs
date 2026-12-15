//! Public Related: the admitted repository worker supplies lexical and graph
//! observations, not a pre-ranked list. No root, path, source line, worker
//! exception, or command is accepted by this protocol.
use super::{ActionResult, VERSION, inspect_hover::read_observation};
use crate::frames::write_stdio_reply;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufRead, Write},
};

const DENIED: &str = "NATIVE_INSPECT_RELATED_UNAVAILABLE";
const FAILED: &str = "RELATED_OBSERVATION_FAILED";
const WINDOW: usize = 96;
const MAX_CANDIDATES: usize = 1000;
const ADVICE: &str = "Results combine persistent lexical retrieval, symbol structure, and workflow context. Use symbol, references, trace, or impact for graph-native questions.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Fact {
    list: usize,
    id: u32,
    local: u32,
    global: u32,
    provider: String,
    structural: String,
    flow: usize,
    pub(super) exact: bool,
}

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Metadata {
    generation: u64,
    total: usize,
    terms: bool,
    available: bool,
    current: bool,
    used: bool,
    backup: bool,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Observation {
    Rows {
        generation: u64,
        total: usize,
        terms: bool,
        available: bool,
        current: bool,
        used: bool,
        backup: bool,
        rows: Vec<Fact>,
    },
    Continue,
    Available {
        readable: Vec<bool>,
    },
    Sealed,
    Failed,
}

pub(super) struct Candidate {
    id: u32,
    local: u32,
    global: u32,
    flow: usize,
    pub(super) contributors: Vec<usize>,
    pub(super) exact: bool,
    pub(super) path: bool,
    structural: f64,
    pub(super) score: f64,
}

// JS Number(score.toFixed(6)), including a tie exactly halfway between
// adjacent decimal values. At least one provider contributes >= 1/2060.
pub(super) fn rounded(score: f64) -> f64 {
    let bits = score.to_bits();
    let shift = 1075 - ((bits >> 52) & 2047) as usize;
    let significand = ((bits & ((1u64 << 52) - 1)) | (1u64 << 52)) as u128;
    let scaled = significand * 1_000_000;
    ((scaled + (1u128 << (shift - 1))) >> shift) as f64 / 1_000_000.0
}

fn rank(rows: Vec<Fact>, limit: usize) -> Result<(Vec<Candidate>, &'static str), &'static str> {
    rank_lists(rows, limit, (limit * 10).min(MAX_CANDIDATES))
}

// Semantic Search uses the same reciprocal rank and workflow boosts, but
// its stock external provider budget is twenty, not ten, per result.
pub(super) fn rank_lists(
    rows: Vec<Fact>,
    limit: usize,
    external: usize,
) -> Result<(Vec<Candidate>, &'static str), &'static str> {
    let cap = (limit * 20).clamp(100, MAX_CANDIDATES);
    let mut ranks = [0usize; 4];
    let mut previous = 0;
    let mut ids: BTreeMap<u32, usize> = BTreeMap::new();
    let mut fused = Vec::<Candidate>::new();
    let (mut git, mut zoekt) = (false, false);
    for (slot, fact) in rows.into_iter().enumerate() {
        let list = fact.list;
        match (list, fact.provider.as_str()) {
            (0, "zoekt") => zoekt = true,
            (0, "git-grep") => git = true,
            (1, "sqlite-fts5") | (2, "tree-sitter") | (3, "graph-path") => {}
            _ => return Err(DENIED),
        }
        let structural = fact.structural.parse::<f64>().map_err(|_| DENIED)?;
        ranks[list] += 1;
        if list < previous
            || ranks[list] > if list == 0 { 2 * external } else { cap }
            || fact.flow > 3
            || (list != 2 && fact.exact)
            || !(0.0..=0.16).contains(&structural)
            || (list != 1 && structural != 0.0)
        {
            return Err(DENIED);
        }
        previous = list;
        let index = *ids.entry(fact.id).or_insert_with(|| {
            let next = fused.len();
            fused.push(Candidate {
                id: fact.id,
                local: fact.local,
                global: fact.global,
                flow: fact.flow,
                contributors: Vec::new(),
                exact: false,
                path: false,
                structural: 0.0,
                score: 0.0,
            });
            next
        });
        let row = &mut fused[index];
        if (row.local, row.global, row.flow) != (fact.local, fact.global, fact.flow) {
            return Err(DENIED);
        }
        row.contributors.push(slot);
        row.structural = row.structural.max(structural);
        row.exact |= fact.exact;
        row.path |= list == 3;
        row.score += 1.0 / ((60 + ranks[list]) as f64);
    }
    let order =
        |a: &Candidate, b: &Candidate| b.score.total_cmp(&a.score).then(a.local.cmp(&b.local));
    for row in &mut fused {
        row.score += row.structural;
    }
    fused.sort_by(order);
    fused.truncate(cap);
    for row in &mut fused {
        let bonus = [0.0, 0.04, 0.08, 0.12][row.flow]
            + if row.exact { 0.08 } else { 0.0 }
            + if row.path { 0.04 } else { 0.0 };
        row.score += bonus;
    }
    fused.sort_by(order);
    let strategy = if zoekt {
        "zoekt-fts5-tree-sitter-graph"
    } else if git {
        "git-grep-fts5-tree-sitter-graph"
    } else {
        "fts5-tree-sitter-graph"
    };
    Ok((fused, strategy))
}

type Reply = Result<Observation, &'static str>;

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    raw: &[u16],
    limit: usize,
    sources: usize,
) -> ActionResult {
    if !(1..=1000).contains(&limit) || sources == 0 {
        return Err(DENIED);
    }
    if relai_config_domain::config::trim(&String::from_utf16_lossy(raw)).is_empty() {
        return Ok(json!({"ok":false,"workspace":alias,"invalid":"empty"}));
    }
    let mut ordinal = 0usize;
    let result = collect(alias, limit, sources, |mut step| {
        step["ordinal"] = json!(ordinal);
        let request = json!({"version":VERSION,"requestId":id,"readinessRequest":step});
        if !write_stdio_reply(output, &request, true).map_err(|_| DENIED)? {
            return Err(DENIED);
        }
        let answer = read_observation::<Observation>(input, id, ordinal)?;
        ordinal += 1;
        if matches!(answer, Observation::Failed) {
            Err(FAILED)
        } else {
            Ok(answer)
        }
    });
    if matches!(result, Err(FAILED)) {
        return Ok(json!({"ok":false,"workspace":alias,"failed":true}));
    }
    result
}

fn collect(
    alias: &str,
    limit: usize,
    sources: usize,
    mut ask: impl FnMut(Value) -> Reply,
) -> ActionResult {
    let mut index = Vec::new();
    let mut next = ADVICE;
    let mut strategy = String::new();
    let mut retrieval = Value::Null;
    let mut found = 0usize;
    let mut truncated = false;
    let mut selected = Vec::new();
    let mut seen = BTreeSet::new();
    for source in 0..sources {
        let mut all = Vec::new();
        let mut prior = None;
        let meta = loop {
            let offset = all.len();
            let Observation::Rows {
                generation,
                total,
                terms,
                available,
                current,
                used,
                backup,
                rows,
            } = ask(json!({"kind":"rows","source":source,"offset":offset,"limit":limit}))?
            else {
                return Err(DENIED);
            };
            let meta = Metadata {
                generation,
                total,
                terms,
                available,
                current,
                used,
                backup,
            };
            if generation == 0
                || total > 5 * MAX_CANDIDATES
                || (!terms && total != 0)
                || prior.as_ref().is_some_and(|p| p != &meta)
                || offset > total
                || rows.len() != (total - offset).min(WINDOW)
            {
                return Err(DENIED);
            }
            all.extend(rows);
            if all.len() == total {
                break meta;
            }
            prior = Some(meta);
        };
        index.push(meta.generation);
        let (mut ranked, selection) = rank(all, limit)?;
        if source == 0 {
            if !meta.terms {
                next = "Use a more specific query.";
            }
            strategy = if sources > 1 {
                format!("multi-source-{selection}")
            } else {
                selection.to_owned()
            };
            retrieval = json!({"degraded":!meta.current || !meta.available || !meta.backup,
                "zoekt":{"available":meta.available,"current":meta.current},
                "fallback":{"provider":"git-grep","used":meta.used,"available":meta.backup}});
        }
        found = found.checked_add(ranked.len()).ok_or(DENIED)?;
        truncated |= ranked.len() > limit;
        ranked.truncate(limit);
        // Request source lines only for the chosen original rows. Unreadable
        // winners are omitted without taking unranked substitutes.
        let slots: Vec<_> = ranked.iter().map(|row| row.contributors[0]).collect();
        let mut start = 0;
        let available = loop {
            let end = (start + WINDOW).min(slots.len());
            let last = end == slots.len();
            match ask(
                json!({"kind":"select","source":source,"slots":&slots[start..end],"last":last}),
            )? {
                Observation::Continue if !last => start = end,
                Observation::Available { readable } if last && readable.len() == slots.len() => {
                    break readable;
                }
                _ => return Err(DENIED),
            }
        };
        for (row, ok) in ranked.into_iter().zip(available) {
            if !ok || !seen.insert(row.id) {
                continue;
            }
            selected.push((rounded(row.score), row.global, source, row.contributors));
        }
    }
    if !matches!(ask(json!({"kind":"seal"}))?, Observation::Sealed) {
        return Err(DENIED);
    }
    if sources > 1 {
        selected.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        truncated |= selected.len() > limit;
        selected.truncate(limit);
        retrieval = Value::Null;
    }
    let files=selected.into_iter().map(|(score,_,source,parts)|
        json!({"source":source,"slot":parts[0],"score":score,"contributors":parts})).collect::<Vec<_>>();
    Ok(
        json!({"ok":true,"workspace":alias,"action":"related","index":index,"strategy":strategy,
        "semanticEmbeddings":false,"retrieval":retrieval,"files":files,"matchCount":found,"truncated":truncated,
        "next":next,"intelligence":{"mode":"native","primary":"relai-native","supporting":[],
        "authority":"repository-structural","fallbackUsed":false}}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    fn row(list: usize, id: u32, flow: usize) -> Fact {
        Fact {
            list,
            id,
            local: id,
            global: id,
            provider: ["git-grep", "sqlite-fts5", "tree-sitter", "graph-path"][list].into(),
            structural: if list == 1 { "0.08" } else { "0" }.into(),
            flow,
            exact: list == 2,
        }
    }
    fn page(total: usize, rows: Vec<Fact>) -> Observation {
        Observation::Rows {
            generation: 44,
            total,
            terms: true,
            available: false,
            current: false,
            used: true,
            backup: true,
            rows,
        }
    }
    fn available(readable: &[bool]) -> Observation {
        Observation::Available {
            readable: readable.to_vec(),
        }
    }
    fn exercise(limit: usize, n: usize, pages: Vec<Observation>) -> ActionResult {
        let mut steps = VecDeque::from(pages);
        let answer = collect("repo", limit, n, |step| {
            assert!(serde_json::to_vec(&step).unwrap().len() < 900);
            Ok(steps.pop_front().unwrap())
        });
        assert!(steps.is_empty());
        answer
    }

    #[test]
    fn ranking_fuses_by_path_before_boosts_and_preserves_slot_union() {
        let rows = vec![
            row(0, 2, 0),
            row(1, 1, 3),
            row(1, 2, 0),
            row(2, 2, 0),
            row(3, 2, 0),
        ];
        let (ranked, strategy) = rank(rows, 8).unwrap();
        assert_eq!(strategy, "git-grep-fts5-tree-sitter-graph");
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].contributors, [0, 2, 3, 4]);
        assert_eq!(
            rounded(ranked[0].score),
            rounded(3.0 / 61.0 + 1.0 / 62.0 + 0.08 + 0.12)
        );
        assert_eq!(rounded(ranked[1].score), 0.216393);
        assert_eq!(rounded(0.0078125), 0.007813);
        assert_eq!(rounded(0.0234375), 0.023438);
    }

    #[test]
    fn workflow_boost_cannot_rescue_a_candidate_after_the_fusion_cut() {
        let mut rows = (0..100).map(|i| row(0, i, 0)).collect::<Vec<_>>();
        for r in &mut rows {
            r.provider = "zoekt".into();
        }
        rows.extend((100..200).map(|i| row(2, i, if i == 199 { 3 } else { 0 })));
        let (ranked, strategy) = rank(rows, 10).unwrap();
        assert_eq!(ranked.len(), 200);
        assert_eq!(strategy, "zoekt-fts5-tree-sitter-graph");
        let mut rows = (0..100).map(|i| row(1, i, 0)).collect::<Vec<_>>();
        rows.push(row(3, 110, 3));
        let (ranked, _) = rank(rows, 1).unwrap();
        assert_eq!(ranked.len(), 100);
        assert!(ranked.iter().all(|r| r.id != 110));
    }

    #[test]
    fn multi_source_counts_before_unreadable_exclusions_and_distinguishes_an_empty_query() {
        let result = exercise(
            1,
            2,
            vec![
                page(2, vec![row(0, 0, 0), row(0, 1, 0)]),
                available(&[false]),
                page(1, vec![row(1, 2, 0)]),
                available(&[true]),
                Observation::Sealed,
            ],
        )
        .unwrap();
        assert_eq!(result["matchCount"], 3);
        assert_eq!(result["truncated"], true);
        assert_eq!(result["files"][0]["source"], 1);
        assert_eq!(
            result["strategy"],
            "multi-source-git-grep-fts5-tree-sitter-graph"
        );
        assert_eq!(result["index"], json!([44, 44]));
        assert!(result["retrieval"].is_null());
        let mut empty = page(0, vec![]);
        if let Observation::Rows { terms, .. } = &mut empty {
            *terms = false;
        }
        let answer = exercise(8, 1, vec![empty, available(&[]), Observation::Sealed]).unwrap();
        assert_eq!(answer["next"], "Use a more specific query.");
        assert_eq!(answer["retrieval"]["degraded"], true);
        assert_eq!(answer["files"], json!([]));
        let mut sink = Vec::new();
        let result = run(&mut &b""[..], &mut sink, "id", "repo", &[32], 5, 1).unwrap();
        assert_eq!(result["invalid"], "empty");
        assert!(sink.is_empty());
    }

    #[test]
    fn paging_selects_each_slot_only_once_and_rejects_unsealed_or_tampered_facts() {
        let first = || page(97, (0..96).map(|i| row(1, i, 0)).collect());
        let result = exercise(
            100,
            1,
            vec![
                first(),
                page(97, vec![row(1, 96, 0)]),
                Observation::Continue,
                available(&[true; 97]),
                Observation::Sealed,
            ],
        )
        .unwrap();
        assert_eq!(result["files"].as_array().unwrap().len(), 97);
        assert_eq!(result["files"][96]["slot"], 96);
        let mut stale = page(97, vec![row(1, 96, 0)]);
        if let Observation::Rows { generation, .. } = &mut stale {
            *generation = 45;
        }
        assert!(exercise(100, 1, vec![first(), stale]).is_err());
        assert!(exercise(1, 1, vec![page(1, vec![row(3, 0, 4)])]).is_err());
        assert!(
            exercise(
                1,
                1,
                vec![page(0, vec![]), available(&[]), Observation::Continue]
            )
            .is_err()
        );
        assert!(exercise(1, 1, vec![page(1, vec![row(1, 0, 0)]), available(&[])]).is_err());
        assert!(exercise(1, 1, vec![page(2, vec![row(3, 0, 0), row(1, 0, 0)])]).is_err());
        let mut bad = row(1, 0, 0);
        bad.structural = "NaN".into();
        assert!(rank(vec![bad], 1).is_err());
        let mut sink = Vec::new();
        let mut input=&b"{\"version\":2,\"requestId\":\"foreign\",\"readiness\":{\"ordinal\":0,\"observation\":{\"kind\":\"failed\"}}}\n"[..];
        assert!(run(&mut input, &mut sink, "id", "repo", &[120], 1, 1).is_err());
        assert_eq!(sink.iter().filter(|&&b| b == b'\n').count(), 1);
    }
}
