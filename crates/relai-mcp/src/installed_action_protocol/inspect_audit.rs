//! Audit is a single admitted snapshot, never two public tool invocations.
//! Reuse the canonical graph analysis and readiness matcher. Each freshness
//! flag and the primary command inventory must belong to that same snapshot.
use super::{
    ActionResult, VERSION, inspect_architecture, inspect_hover::read_observation, inspect_readiness,
};
use crate::frames::write_stdio_reply;
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{BufRead, Write};

const DENIED: &str = "NATIVE_INSPECT_AUDIT_UNAVAILABLE";
const NEXT: &str = "Audit fast path: review modules/entryPoints/hotspots/cycles, then read recommended entry points and run relai_validate checks.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Freshness {
    source: usize,
    generation: u64,
    stale: bool,
    background_refresh: bool,
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    limit: usize,
    sources: usize,
) -> ActionResult {
    let (mut graph, mut ordinal) =
        inspect_architecture::run(input, output, id, alias, limit, sources)?;
    if graph["failed"] == true {
        return Ok(graph);
    }
    let primary = graph["index"][0].as_u64().ok_or(DENIED)?;
    for source in 0..sources {
        let frame = json!({"version":VERSION, "requestId":id,
            "readinessRequest":{"ordinal":ordinal, "auditSource":source}});
        if !write_stdio_reply(output, &frame, true).map_err(|_| DENIED)? {
            return Err(DENIED);
        }
        let flags = read_observation::<Freshness>(input, id, ordinal).map_err(|_| DENIED)?;
        ordinal = ordinal.checked_add(1).ok_or(DENIED)?;
        if flags.source != source || graph["index"][source].as_u64() != Some(flags.generation) {
            return Err(DENIED);
        }
        let report = if sources == 1 {
            &mut graph["architecture"]
        } else {
            &mut graph["architecture"]["sources"][source]
        };
        report["strategy"] = Value::from("audit-fast");
        report["stale"] = Value::Bool(flags.stale);
        report["backgroundRefresh"] = Value::Bool(flags.background_refresh);
    }
    if sources > 1 {
        graph["architecture"]["strategy"] = Value::from("multi-source-audit-fast");
    }
    let readiness =
        inspect_readiness::run_at(input, output, id, alias, ordinal as u64, Some(primary))?;
    if readiness["ok"] != true {
        return Err(DENIED);
    }
    // Keep the two typed slot maps separate. The host expands only ordinal
    // selections from the original observation; it never opens a second index.
    Ok(
        json!({"ok":true, "workspace":alias, "action":"audit", "graph":graph,
        "readiness":readiness, "next":NEXT}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn rows(sources: usize) -> Vec<Value> {
        let mut steps = vec![];
        for source in 0..sources {
            steps.push(
                json!({"kind":"graph","generation":10+source,"nodes":0,"total":0,
              "edges":0,"truncated":false}),
            );
            steps.push(json!({"kind":"names","classes":[]}));
        }
        steps.push(json!({"kind":"sealed"}));
        for source in 0..sources {
            steps.push(
                json!({"source":source,"generation":10+source,"stale":source==0,
              "backgroundRefresh":source==0}),
            );
        }
        steps.push(
            json!({"kind":"facts","generation":10,"languages":[],"commandCount":2,
          "warningCount":0,"checkCounts":[1,2,3],"serverCount":0}),
        );
        steps.push(json!({"kind":"labels","parts":["RABvAGMAdABvAHIA","YgB1AGkAbABkAA=="],"splitLast":false}));
        steps.push(json!({"kind":"sealed"}));
        steps
    }

    fn answer(sources: usize, steps: Vec<Value>) -> ActionResult {
        let mut input = vec![];
        let mut output = vec![];
        for (ordinal, observation) in steps.into_iter().enumerate() {
            let row = json!({"version":VERSION,"requestId":"id","readiness":{"ordinal":ordinal,"observation":observation}});
            writeln!(input, "{row}").unwrap();
        }
        let value = run(
            &mut Cursor::new(input),
            &mut output,
            "id",
            "sample",
            8,
            sources,
        );
        for (ordinal, line) in std::str::from_utf8(&output).unwrap().lines().enumerate() {
            let row: Value = serde_json::from_str(line).unwrap();
            assert_eq!(row["readinessRequest"]["ordinal"], ordinal);
        }
        value
    }

    #[test]
    fn cached_graph_and_primary_readiness_are_one_ordered_exchange() {
        let single = answer(1, rows(1)).unwrap();
        assert_eq!(single["action"], "audit");
        assert_eq!(single["graph"]["architecture"]["strategy"], "audit-fast");
        assert_eq!(single["graph"]["architecture"]["stale"], true);
        assert_eq!(single["graph"]["architecture"]["backgroundRefresh"], true);
        assert_eq!(single["readiness"]["diagnosticCommands"], 1);
        assert_eq!(single["readiness"]["diagnosticsExecuted"], false);
        assert_eq!(single["next"], NEXT);
        let multi = answer(2, rows(2)).unwrap();
        let graph = &multi["graph"]["architecture"];
        assert_eq!(graph["strategy"], "multi-source-audit-fast");
        assert!(graph.get("stale").is_none());
        assert_eq!(graph["sources"][0]["strategy"], "audit-fast");
        assert_eq!(graph["sources"][0]["stale"], true);
        assert_eq!(graph["sources"][1]["backgroundRefresh"], false);
        assert_eq!(multi["readiness"]["index"], 10);
    }

    #[test]
    fn no_disclosure_across_generations_missing_seals_or_foreign_inventory() {
        for (i, field, value) in [
            (5, "source", json!(1)),
            (6, "generation", json!(10)),
            (7, "generation", json!(11)),
            (7, "serverCount", json!(1)),
            (6, "path", json!("untrusted")),
            (8, "splitLast", json!(true)),
        ] {
            let mut steps = rows(2);
            steps[i][field] = value;
            assert!(answer(2, steps).is_err(), "{i} {field}");
        }
        let mut steps = rows(2);
        steps.pop();
        assert!(answer(2, steps).is_err());
        let failure = answer(1, vec![json!({"kind":"failed"})]).unwrap();
        assert_eq!(
            failure,
            json!({"ok":false,"workspace":"sample","failed":true})
        );
    }
}
