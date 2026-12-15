//! Installed semantic Search. Only the authorized repository worker sees
//! paths and source text. Selection is by position in that pinned generation.
use super::{
    ActionResult, VERSION,
    inspect_hover::read_observation,
    inspect_related::{Fact, rank_lists, rounded},
};
use crate::frames::write_stdio_reply;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    io::{BufRead, Write},
};

const DENIED: &str = "NATIVE_SEMANTIC_SEARCH_UNAVAILABLE";
const FAILED: &str = "SEMANTIC_OBSERVATION_FAILED";
const PRIVACY: &str = "All parsing, graph indexing, and ranking run locally. No source text is sent to an external service.";
const NEXT: &str = "Batched semantic search completed in one call. Inspect only the strongest returned candidates before widening the search.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Input {
    terms: Vec<Vec<u16>>,
    batched: bool,
    max_bytes: Option<f64>,
}

impl Input {
    pub(super) fn valid(&self, limit: Option<f64>) -> bool {
        (1..=if self.batched { 4 } else { 1 }).contains(&self.terms.len())
            && self
                .terms
                .iter()
                .all(|term| (1..=2000).contains(&term.len()))
            && self
                .max_bytes
                .is_none_or(|n| (1000.0..=393216.0).contains(&n))
            && limit.is_none_or(|n| (1.0..=100.0).contains(&n))
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Observation {
    Ready {
        first: usize,
        count: usize,
    },
    Rows {
        generation: u64,
        total: usize,
        terms: bool,
        available: bool,
        current: bool,
        used: bool,
        backup: bool,
        index_cut: bool,
        coverage: Vec<u8>,
        rows: Vec<Fact>,
    },
    Continue,
    Readable {
        slots: Vec<bool>,
    },
    Graph {
        truncated: bool,
        eligible: Vec<bool>,
    },
    // Serialized byte lengths before/after source qualification plus
    // locale collation classes. They are facts, not proposed selections.
    Measures {
        generation: u64,
        rows: Vec<(usize, usize, u32, u32, String)>,
    },
    Sealed,
    Failed,
}
type Answer = Result<Observation, &'static str>;

#[derive(Clone, Copy)]
struct Seed {
    exact: bool,
    path: bool,
    coverage: u8,
    score: f64,
}

fn diffuse(files: &[Seed], limit: usize) -> bool {
    if files.is_empty() {
        return false;
    }
    if files.len() >= limit.min(8) {
        return true;
    }
    let top = &files[..files.len().min(3)];
    let coverage = top.iter().map(|s| s.coverage).max().unwrap_or(0);
    let gap = files[0].score - files.get(1).map_or(0.0, |s| s.score);
    if (coverage >= 75 && top.iter().any(|s| s.exact))
        || (coverage >= 90 && gap >= 0.03 && top.iter().any(|s| s.path))
    {
        return false;
    }
    files.len() < 3 || coverage < 90 || gap < 0.03
}

struct Plan {
    limit: usize,
    bytes: usize,
    multi: bool,
    merge_limit: usize,
}

struct Source {
    generation: u64,
    count: usize,
    truncated: bool,
    strategy: String,
    retrieval: Value,
    keep: Vec<bool>,
    baseline: Option<Vec<Seed>>,
}

fn observe_source(
    ask: &mut impl FnMut(Value) -> Answer,
    term: usize,
    source: usize,
    plan: &Plan,
) -> Result<Source, &'static str> {
    let limit = plan.limit;
    let mut all = Vec::new();
    let mut coverage = Vec::new();
    let mut prior = None;
    let (generation, _, _, available, current, used, backup, index_cut) = loop {
        let offset = all.len();
        let Observation::Rows {
            generation,
            total,
            terms,
            available,
            current,
            used,
            backup,
            index_cut,
            rows,
            coverage: seen,
        } = ask(json!({"kind":"rows","term":term,"source":source,"offset":offset}))?
        else {
            return Err(DENIED);
        };
        let metadata = (
            generation, total, terms, available, current, used, backup, index_cut,
        );
        if generation == 0
            || total > 5000
            || (!terms && total != 0)
            || prior.is_some_and(|value| value != metadata)
            || offset > total
            || rows.len() != (total - offset).min(96)
            || rows.len() != seen.len()
            || seen.iter().any(|&n| n > 100)
        {
            return Err(DENIED);
        }
        all.extend(rows);
        coverage.extend(seen);
        if all.len() == total {
            break metadata;
        }
        prior = Some(metadata);
    };
    let (mut ranked, strategy) = rank_lists(all, limit, (limit * 20).min(1000))?;
    let count = ranked.len();
    ranked.truncate(limit);
    let winners = ranked
        .iter()
        .map(|row| (row.contributors[0], rounded(row.score)))
        .collect::<Vec<_>>();
    let mut start = 0;
    let readable = loop {
        let end = (start + 24).min(winners.len());
        let last = end == winners.len();
        match ask(
            json!({"kind":"select","term":term,"source":source,"winners":&winners[start..end],"last":last}),
        )? {
            Observation::Continue if !last => start = end,
            Observation::Readable { slots } if last && slots.len() == winners.len() => break slots,
            _ => return Err(DENIED),
        }
    };
    let seeds = ranked
        .iter()
        .zip(readable)
        .filter(|(_, ok)| *ok)
        .map(|(row, _)| Seed {
            exact: row.exact,
            path: row.path,
            score: rounded(row.score),
            coverage: row
                .contributors
                .iter()
                .map(|&i| coverage[i])
                .max()
                .unwrap_or(0),
        })
        .collect::<Vec<_>>();
    let expand = diffuse(&seeds, limit);
    let Observation::Graph {
        truncated,
        eligible,
    } = ask(json!({"kind":"graph","term":term,
        "source":source,"expand":expand,"maxSeeds":limit.clamp(8,20),"maxEdges":(limit*200).clamp(500,4000)}))?
    else {
        return Err(DENIED);
    };
    if eligible.len() > limit || (!expand && (truncated || !eligible.is_empty())) {
        return Err(DENIED);
    }
    let baseline = eligible.is_empty();
    let keep = if baseline {
        vec![true; seeds.len()]
    } else {
        eligible
    };
    let matches = keep.iter().filter(|&&b| b).count();
    Ok(Source {
        generation,
        count: count.max(matches),
        truncated: truncated || index_cut || count > limit,
        strategy: format!(
            "local-hybrid-{strategy}{}",
            if expand { "-graph-diffusion" } else { "" }
        ),
        retrieval: json!({"degraded":!current||!available||!backup,
            "zoekt":{"available":available,"current":current},
            "fallback":{"provider":"git-grep","used":used,"available":backup}}),
        keep,
        baseline: baseline.then_some(seeds),
    })
}

struct Summary {
    found: usize,
    returned: usize,
    bytes: usize,
    files: BTreeSet<u32>,
    truncated: bool,
}

fn select(
    ask: &mut impl FnMut(Value) -> Answer,
    term: usize,
    pages: Vec<Source>,
    plan: &Plan,
    batch: Option<(&mut usize, &mut usize)>,
    stats: &mut Summary,
) -> ActionResult {
    let mut truncated = pages.iter().any(|page| page.truncated);
    let count: usize = pages.iter().map(|page| page.count).sum();
    let mut ranked = Vec::new();
    for (source, page) in pages.iter().enumerate() {
        let Observation::Measures { generation, rows } = ask(
            json!({"kind":"measure","term":term,"source":source,"baseline":page.baseline.is_some()}),
        )?
        else {
            return Err(DENIED);
        };
        if generation != page.generation || rows.len() != page.keep.len() {
            return Err(DENIED);
        }
        let mut used = 2usize;
        for (slot, (raw, display, collation, id, decimal)) in rows.into_iter().enumerate() {
            if !page.keep[slot] {
                continue;
            }
            let score = decimal.parse::<f64>().map_err(|_| DENIED)?;
            if !(0.0..=10000.0).contains(&score)
                || raw == 0
                || display == 0
                || page
                    .baseline
                    .as_ref()
                    .is_some_and(|s| s[slot].score != score)
            {
                return Err(DENIED);
            }
            used = used
                .saturating_add(raw)
                .saturating_add(usize::from(used > 2));
            if plan.bytes != 0 && used > plan.bytes {
                truncated = true;
                break;
            }
            ranked.push((score, collation, source, slot, id, display));
        }
    }
    let mut bytes = 0usize;
    if plan.multi {
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let budget = if plan.bytes == 0 { 393216 } else { plan.bytes };
        let n = ranked
            .iter()
            .take(plan.merge_limit)
            .take_while(|item| {
                if item.5 > budget - bytes {
                    return false;
                }
                bytes += item.5;
                true
            })
            .count();
        truncated |= n < ranked.len();
        ranked.truncate(n);
    }
    let batched = batch.is_some();
    if let Some((remaining, space)) = batch {
        bytes = 0;
        let mut n = 0;
        for item in &ranked {
            let length = item.5.saturating_add(usize::from(n > 0));
            if *remaining == 0 || length > *space {
                break;
            }
            *remaining -= 1;
            *space -= length;
            bytes += length;
            n += 1;
            stats.files.insert(item.4);
        }
        truncated |= n < ranked.len();
        ranked.truncate(n);
    }
    stats.found += count;
    stats.returned += ranked.len();
    stats.bytes += bytes;
    stats.truncated |= truncated;
    let mut reply = json!({"ok":true,"strategy":if plan.multi {"multi-source-local-hybrid"} else {&pages[0].strategy},
        "neuralEmbeddings":false,"privacy":PRIVACY,"resultCount":count,"truncated":truncated,
        "positions":ranked.iter().map(|item|(item.2,item.3)).collect::<Vec<_>>(),
        "generations":pages.iter().map(|p|p.generation).collect::<Vec<_>>(),
        "retrieval":pages.iter().map(|p|&p.retrieval).collect::<Vec<_>>()});
    if plan.multi || batched {
        reply["returnedBytes"] = json!(bytes);
    }
    Ok(reply)
}

fn execute(
    alias: &str,
    input: &Input,
    limit: Option<f64>,
    sources: usize,
    mut ask: impl FnMut(Value) -> Answer,
) -> ActionResult {
    if !input.valid(limit) || sources == 0 {
        return Err(DENIED);
    }
    let mut terms = Vec::new();
    for (i, term) in input.terms.iter().enumerate() {
        if relai_config_domain::config::trim(&String::from_utf16_lossy(term)).is_empty() {
            return Ok(json!({"ok":false,"workspace":alias,"invalid":"empty"}));
        }
        if !input.terms[..i].contains(term) {
            terms.push(i);
        }
    }
    let total = limit.unwrap_or(if input.batched { 40.0 } else { 20.0 });
    let mut remaining = total as usize;
    let mut space = input
        .max_bytes
        .unwrap_or(if input.batched { 393216.0 } else { 0.0 }) as usize;
    let initial = space;
    let plan = Plan {
        limit: remaining.div_ceil(terms.len()),
        bytes: if input.batched {
            space.div_ceil(terms.len()).max(1000)
        } else {
            space
        },
        multi: sources > 1,
        merge_limit: if input.batched {
            remaining.div_ceil(terms.len())
        } else {
            total.ceil() as usize
        },
    };
    let Observation::Ready { first, count } = ask(json!({"kind":"start","terms":terms,
        "limit":plan.limit,"bytes":plan.bytes}))?
    else {
        return Err(DENIED);
    };
    if first == 0 || first > sources || !(count == 1 || (first == 1 && count == sources)) {
        return Err(DENIED);
    }
    let mut stats = Summary {
        found: 0,
        returned: 0,
        bytes: 0,
        files: BTreeSet::new(),
        truncated: false,
    };
    let mut results = Vec::new();
    for term in 0..terms.len() {
        let mut pages = Vec::new();
        for source in 0..count {
            pages.push(observe_source(&mut ask, term, source, &plan)?);
        }
        results.push(select(
            &mut ask,
            term,
            pages,
            &plan,
            input.batched.then_some((&mut remaining, &mut space)),
            &mut stats,
        )?);
    }
    if !matches!(ask(json!({"kind":"seal"}))?, Observation::Sealed) {
        return Err(DENIED);
    }
    let mut result = if input.batched {
        json!({"ok":true,"strategy":"batched-hybrid-read-pool","terms":terms,"queryCount":terms.len(),
            "maxBytes":initial,"results":results,"matchCount":stats.found,"resultCount":stats.returned,
            "returnedBytes":stats.bytes,"uniqueFileCount":stats.files.len(),"truncated":stats.truncated,"next":NEXT})
    } else {
        results.pop().ok_or(DENIED)?
    };
    result["workspace"] = json!(alias);
    Ok(result)
}

pub(super) fn run(
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    id: &str,
    alias: &str,
    input: &Input,
    limit: Option<f64>,
    sources: usize,
) -> ActionResult {
    let mut ordinal = 0usize;
    let result = execute(alias, input, limit, sources, |mut step| {
        step["ordinal"] = json!(ordinal);
        let request = json!({"version":VERSION,"requestId":id,"readinessRequest":step});
        if !write_stdio_reply(writer, &request, true).map_err(|_| DENIED)? {
            return Err(DENIED);
        }
        let reply = read_observation::<Observation>(reader, id, ordinal)?;
        ordinal += 1;
        if matches!(reply, Observation::Failed) {
            Err(FAILED)
        } else {
            Ok(reply)
        }
    });
    if matches!(result, Err(FAILED)) {
        return Ok(json!({"ok":false,"workspace":alias,"failed":true}));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    fn input(batched: bool) -> Input {
        Input {
            terms: vec![vec![65]],
            batched,
            max_bytes: None,
        }
    }
    #[test]
    fn single_or_batch_and_bounds_before_lookup() {
        let mut q = input(false);
        q.terms.push(vec![66]);
        assert!(!q.valid(None));
        q.batched = true;
        assert!(!q.valid(Some(101.0)));
        q.max_bytes = Some(999.0);
        assert!(!q.valid(None));
        q.max_bytes = Some(1000.0);
        q.terms[1] = vec![32];
        assert_eq!(
            execute("a", &q, None, 1, |_| panic!()).unwrap()["invalid"],
            "empty"
        );
        q.terms[1] = vec![66; 2001];
        assert!(!q.valid(None));
    }
    #[test]
    fn exact_gap_and_top_three_determine_diffusion() {
        let mut seed = Seed {
            exact: true,
            path: false,
            coverage: 75,
            score: 0.8,
        };
        assert!(!diffuse(&[], 1));
        assert!(diffuse(&[seed], 1));
        assert!(!diffuse(&[seed], 8));
        seed.coverage = 74;
        assert!(diffuse(&[seed], 8));
        seed.exact = false;
        seed.path = true;
        seed.coverage = 90;
        assert!(!diffuse(&[seed], 8));
        assert!(diffuse(&[seed, seed], 8));
    }
    #[test]
    fn deduplicated_budget_uses_all_terms_and_single_seal() {
        let mut q = input(true);
        q.terms = vec![vec![65], vec![65], vec![66]];
        q.max_bytes = Some(1000.0);
        let mut seen = Vec::new();
        let body=execute("p",&q,Some(1.0),1,|step|{
            let kind=step["kind"].as_str().unwrap();
            seen.push(kind.to_string());
            Ok(match kind{
                "start"=>{assert_eq!(step["terms"],json!([0,2]));assert_eq!(step["bytes"],1000);
                    Observation::Ready{first:1,count:1}},
                "rows"=>serde_json::from_value(json!({"kind":"rows","generation":5,"terms":true,
                    "available":false,"current":false,"used":true,"backup":true,"total":1,"indexCut":false,
                    "coverage":[0],"rows":[{"list":0,"id":1,"local":1,"global":1,"flow":0,
                    "structural":"0","provider":"git-grep","exact":false}]})).unwrap(),
                "select"=>{assert_eq!(step["winners"],json!([[0,0.016393]]));Observation::Readable{slots:vec![true]}},
                "graph"=>{assert_eq!(step["expand"],true); Observation::Graph{eligible:vec![true],truncated:false}},
                "measure"=>Observation::Measures{generation:5,rows:vec![(123,123,0,7,"1".into())]},
                "seal"=>Observation::Sealed,
                _=>panic!(),
            })
        }).unwrap();
        assert_eq!(body["matchCount"], 2);
        assert_eq!(body["resultCount"], 1);
        assert_eq!(body["returnedBytes"], 123);
        assert_eq!(body["uniqueFileCount"], 1);
        assert_eq!(body["results"][1]["truncated"], true);
        assert_eq!(seen.iter().filter(|s| s.as_str() == "seal").count(), 1);
    }
    #[test]
    fn qualification_and_generation_are_checked_before_disclosure() {
        let source = || Source {
            generation: 2,
            count: 1,
            truncated: false,
            strategy: "test".into(),
            retrieval: Value::Null,
            keep: vec![true],
            baseline: None,
        };
        let mut stats = Summary {
            found: 0,
            returned: 0,
            bytes: 0,
            files: BTreeSet::new(),
            truncated: false,
        };
        let plan = Plan {
            limit: 2,
            bytes: 1000,
            multi: true,
            merge_limit: 2,
        };
        let mut measures = |s: Value| {
            Ok(Observation::Measures {
                generation: 2,
                rows: vec![(
                    500,
                    510,
                    1 - s["source"].as_u64().unwrap() as u32,
                    0,
                    "0.2".into(),
                )],
            })
        };
        let r = select(
            &mut measures,
            0,
            vec![source(), source()],
            &plan,
            None,
            &mut stats,
        )
        .unwrap();
        assert_eq!(r["positions"], json!([[1, 0]]));
        assert_eq!(r["truncated"], true);
        assert!(
            select(
                &mut |_| Ok(Observation::Measures {
                    generation: 3,
                    rows: vec![]
                }),
                0,
                vec![source()],
                &plan,
                None,
                &mut stats
            )
            .is_err()
        );
    }
    #[test]
    fn noncanonical_source_and_serial_failure_never_publish() {
        assert!(
            execute("p", &input(false), None, 1, |_| Ok(Observation::Ready {
                first: 2,
                count: 1
            }))
            .is_err()
        );
        assert!(execute("p", &input(false), None, 1, |_| Err(FAILED)).is_err());
    }
}
