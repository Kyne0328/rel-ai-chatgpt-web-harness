//! Scopes and labels are released constants, never workspace aliases or free text.
//! The three family arrays are admitted together (no partial projection).
use super::{
    Error, HOUR, INTENTS, MAX_SAFE, R, Source, TOTALS, Transaction, gate_obj, keys, need, nums,
    scalar_gate,
};
use serde_json::{Value, json};
use std::collections::HashSet;

const USE_CASES: &[&str] = &[
    "explore",
    "edit",
    "execute",
    "validate",
    "browser",
    "desktop",
    "review_recover",
    "publish",
    "work_session",
    "other",
];
const FAILURES: &[&str] = &[
    "cancelled",
    "timeout",
    "authorization",
    "capacity",
    "transport",
    "policy",
    "workspace",
    "git",
    "process",
    "validation",
    "task",
    "stale",
    "search",
    "desktop",
    "app",
    "internal",
    "unclassified",
];
// Every normal released public actionDefinitions name plus the writer's own
// fallback when boundedLabel returns empty. Dynamic aliases or extensions are
// withheld, not mapped to "unknown-tool" after persistence.
const TOOLS: &[&str] = &[
    "relai_compose",
    "relai_work",
    "relai_snapshot",
    "relai_read",
    "relai_search",
    "relai_inspect",
    "relai_edit",
    "relai_exec",
    "relai_process",
    "relai_ui",
    "relai_browser",
    "relai_desktop",
    "relai_computer",
    "relai_validate",
    "relai_changes",
    "relai_publish",
    "unknown-tool",
];

struct Family {
    monthly: &'static str,
    series: &'static str,
    kind: &'static str,
    first: (&'static str, &'static [&'static str]),
    second: Option<(&'static str, &'static [&'static str])>,
    numbers: &'static [&'static str],
    positive: bool,
    release_cap: usize,
}
const MATRIX: Family = Family {
    monthly: "activityMatrix",
    series: "activityMatrixSeries",
    kind: "activityMatrix",
    first: ("intent", &INTENTS),
    second: Some(("useCase", USE_CASES)),
    numbers: TOTALS.split_at(1).1,
    positive: true,
    release_cap: 256,
};
const REASONS: Family = Family {
    monthly: "failureCategories",
    series: "failureCategorySeries",
    kind: "failureCategory",
    first: ("category", FAILURES),
    second: None,
    numbers: &["failures"],
    positive: true,
    release_cap: 32,
};
const BY_TOOL: Family = Family {
    monthly: "tools",
    series: "toolSeries",
    kind: "tool",
    first: ("tool", TOOLS),
    second: None,
    numbers: TOTALS.split_at(1).1,
    positive: false,
    release_cap: 512,
};
const FAMILIES: &[Family] = &[MATRIX, REASONS, BY_TOOL];

pub(super) fn init(snapshot: &mut Value) {
    for f in FAMILIES {
        snapshot[f.monthly] = json!([]);
        snapshot[f.series] = json!([]);
    }
}
pub(super) fn dimension_gate(tx: &Transaction, m: &str, src: Source) -> R<()> {
    // Canonical release shape, no missing "empty" arrays or duplicate keys.
    // The summary layer already performs the bounded validated JSON/calendar scan.
    if src == Source::Published {
        let rule = |obj: &str| {
            FAMILIES
                .iter()
                .flat_map(|f| {
                    [
                        format!("json_type({obj},'$.{}') IS 'array'", f.monthly),
                        format!(
                            "json_array_length({obj},'$.{}')<={}",
                            f.monthly, f.release_cap
                        ),
                    ]
                })
                .collect::<Vec<_>>()
                .join(" AND ")
        };
        let sql=format!("SELECT (SELECT count(*)=3 AND count(DISTINCT key)=3 FROM json_each(payload) WHERE key IN ('activityMatrix','failureCategories','tools'))
        AND ({}) AND NOT EXISTS(SELECT 1 FROM json_each(payload,'$.hours') a WHERE (SELECT count(*)<>3 OR count(DISTINCT key)<>3 FROM json_each(a.value) WHERE key IN ('activityMatrix','failureCategories','tools')) OR NOT ({})) FROM analytics_months WHERE month=?1",rule("payload"),rule("a.value"));
        scalar_gate(tx, &sql, m)?;
    }
    Ok(())
}
fn label(obj: &str, field: &str, allowed: &[&str]) -> String {
    let allowed = keys(allowed);
    format!(
        "CASE WHEN json_type({obj},'$.{field}')='text' AND json_extract({obj},'$.{field}') COLLATE BINARY IN ({allowed}) THEN json_extract({obj},'$.{field}') END"
    )
}

pub(super) fn project(tx: &Transaction, m: &str, src: Source, out: &mut Value) -> R<()> {
    dimension_gate(tx, m, src)?;
    let ordered_hours = out["series"]
        .as_array()
        .ok_or(Error::Unavailable)?
        .iter()
        .map(|r| r["hour"].as_str().ok_or(Error::Unavailable))
        .collect::<R<Vec<_>>>()?;
    let (mut pending, mut rt) = (Vec::new(), HashSet::new());
    for f in FAMILIES {
        let monthly = f.monthly;
        let kind = f.kind;
        let (first, first_choices) = f.first;
        let canon = label("v", first, first_choices);
        let (other, dimkey, limit) = if let Some((second, second_choices)) = f.second {
            (
                label("v", second, second_choices),
                format!("json_extract(v,'$.{first}') || char(0) || json_extract(v,'$.{second}')"),
                first_choices.len() * second_choices.len(),
            )
        } else {
            (
                "'_'".to_string(),
                format!("json_extract(v,'$.{first}')"),
                first_choices.len(),
            )
        };
        let srcsql=match src {
            Source::Published=>format!("WITH doc(p) AS MATERIALIZED(SELECT payload FROM analytics_months WHERE month=?1),
          bands(n,h,a) AS MATERIALIZED (
             SELECT -1,'',json_extract(p,'$.{monthly}') FROM doc
             UNION ALL SELECT y.key,json_extract(y.value,'$.hour'),json_extract(y.value,'$.{monthly}') FROM doc,json_each(p,'$.hours') y
          ),
          picked(n,h,k,v,ok) AS MATERIALIZED(
            SELECT n,h,x.key,x.value,(x.type='object' AND json_array_length(a)<={limit})
            FROM bands,json_each(a) x
          )"),
            Source::Counters=>format!("WITH hours(h) AS MATERIALIZED(SELECT DISTINCT bucket FROM analytics_counter_rows WHERE month=?1),
            buckets(n,h) AS MATERIALIZED(SELECT row_number() OVER(ORDER BY h)-2,h FROM hours),
            picked(n,h,k,v,ok) AS MATERIALIZED(
              SELECT n,h,dimension_key,payload,1 FROM buckets JOIN analytics_counter_rows ON month=?1 AND bucket=h AND kind='{kind}'
            )"),
            Source::Absent=>return Err(Error::Unavailable),
        };
        let dim_match = if src == Source::Counters {
            format!("CAST(k AS BLOB) IS CAST(({dimkey}) AS BLOB)")
        } else {
            "1".to_string()
        };
        let dim_keys = if let Some((second, _)) = f.second {
            format!("'{first}','{second}'")
        } else {
            format!("'{first}'")
        };
        let dim_count = 1 + usize::from(f.second.is_some());
        let field_count = f.numbers.len() + dim_count;
        let max_output = 16384usize.min(limit * (ordered_hours.len() + 1));
        let q=format!("{srcsql} SELECT n,{HOUR}, {canon}, {other}, ok AND ({dim_match}) AND {}
              AND (SELECT count(*)={dim_count} AND count(DISTINCT key)={dim_count} AND count(*) FILTER(WHERE type='text')={dim_count}
                   FROM json_each(v) WHERE key IN ({dim_keys}))
              AND (SELECT count(*)={field_count} FROM json_each(v)), {}
            FROM picked ORDER BY n,k LIMIT {}",gate_obj("v",f.numbers),nums("v",f.numbers),max_output+1);
        let mut stmt = tx.prepare(&q)?;
        let mut rows = stmt.query([m])?;
        let (mut by_month, mut by_hour) = (Vec::new(), Vec::new());
        rt.clear();
        while let Some(row) = rows.next()? {
            let n: i64 = row.get(0)?;
            let hour: String = row.get(1)?;
            let first_val: String = row.get(2)?;
            let second_val: String = row.get(3)?;
            let second_good = if let Some((_, c)) = f.second {
                c.contains(&second_val.as_str())
            } else {
                second_val == "_"
            };
            need(
                row.get::<_, bool>(4)?
                    && first_choices.contains(&first_val.as_str())
                    && second_good
                    && rt.insert((n, first_val.clone(), second_val.clone()))
                    && rt.len() <= max_output,
            )?;
            let mut obj = json!({});
            obj[first] = first_val.into();
            if let Some((second, _)) = f.second {
                obj[second] = second_val.into();
            }
            for (i, key) in f.numbers.iter().enumerate() {
                let v: i64 = row.get(5 + i)?;
                need((0..=MAX_SAFE).contains(&v) && (!f.positive || i != 0 || v > 0))?;
                obj[key] = json!(v);
            }
            if n == -1 {
                need(hour.is_empty())?;
                by_month.push(obj);
            } else {
                let index = usize::try_from(n).map_err(|_| Error::Unavailable)?;
                need(ordered_hours.get(index) == Some(&hour.as_str()))?;
                obj["hour"] = hour.into();
                by_hour.push(obj);
            }
        }
        pending.push((f.monthly, f.series, by_month, by_hour));
    }
    for (monthly, series, by_month, by_hour) in pending {
        out[monthly] = by_month.into();
        out[series] = by_hour.into();
    }
    Ok(())
}
