//! Read-side JS navigation from leading, exact literal references within the
//! immutable file grant. These are review hints, not a resolver or a full audit.
use crate::{released_import_impact as pair, released_related_export as related};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const NAME: &str = "relai_inspect";
pub(crate) const AUDIT: &str = "audit";
pub(crate) const FILE_CAP: u64 = pair::FILE_CAP;
const MAX_FILES: usize = 8;
const PREFIX_BYTES: usize = 4096;
const PREFIX_LINES: usize = 24;
const MAX_RESULTS: usize = 200;
const REFUSED: &str = "Scoped code review unavailable. Use a bounded exact sibling JavaScript file grant and supported action arguments.";

pub(crate) fn available(paths: &BTreeSet<String>) -> bool {
    let Some(first) = paths.first() else {
        return false;
    };
    let parent = pair::names(first).0;
    (2..=MAX_FILES).contains(&paths.len())
        && paths
            .iter()
            .all(|p| pair::ordinary(p) && pair::names(p).0 == parent)
}

pub(crate) fn handles(paths: &BTreeSet<String>, args: &Map<String, Value>) -> bool {
    available(paths)
        && match action(args) {
            Some(AUDIT) => true,
            Some(pair::ACTION | related::ACTION) => paths.len() > 2,
            _ => false,
        }
}

fn action(args: &Map<String, Value>) -> Option<&str> {
    args.get("action").and_then(Value::as_str)
}

pub(crate) fn augment(base: Option<Value>, multiple: bool) -> Value {
    let mut tool = base.unwrap_or_else(|| {
        json!({"name":NAME,"title":"Inspect Code Relationships","description":"",
            "annotations":{"readOnlyHint":true,"destructiveHint":false,
            "idempotentHint":true,"openWorldHint":false}})
    });
    let mut fields = tool["inputSchema"]["properties"]
        .as_object()
        .cloned()
        .unwrap_or_else(|| {
            Map::from_iter([
                ("workspace".into(), json!({"type":"string"})),
                ("action".into(), json!({"type":"string","enum":[]})),
            ])
        });
    let mut variants = tool
        .get("inputSchema")
        .map(|s| vec![s.clone()])
        .unwrap_or_default();
    let mut register = |op: &str, req: &[&str], extras: Value, extra_rule: Option<Value>| {
        fields["action"]["enum"]
            .as_array_mut()
            .expect("known inspect enum")
            .push(json!(op));
        let mut props = json!({"workspace":{"type":"string"},"action":{"type":"string","const":op},
            "maxResults":{"type":"number","minimum":1,"maximum":1000}});
        for (key, spec) in extras.as_object().expect("known action fields") {
            props[key] = spec.clone();
            fields.entry(key.clone()).or_insert_with(|| spec.clone());
        }
        fields.insert("maxResults".into(), props["maxResults"].clone());
        let mut schema = json!({"type":"object","additionalProperties":false,
            "required":std::iter::once("workspace").chain(std::iter::once("action"))
                .chain(req.iter().copied()).collect::<Vec<_>>(), "properties":props});
        if let Some(rule) = extra_rule {
            schema["oneOf"] = rule;
        }
        variants.push(schema);
    };
    register(
        AUDIT,
        &[],
        json!({
            "maxFiles":{"type":"number","minimum":1,"maximum":20000},
            "refresh":{"type":"boolean","const":true}
        }),
        None,
    );
    if multiple {
        register(
            pair::ACTION,
            &["paths", "maxDepth"],
            json!({
                "paths":{"type":"array","minItems":1,"maxItems":MAX_FILES,"uniqueItems":true,
                    "items":{"type":"string","minLength":1,"maxLength":160}},
                "maxDepth":{"type":"number","const":1}
            }),
            None,
        );
        register(
            related::ACTION,
            &[],
            json!({
                "query":{"type":"string","minLength":1,"maxLength":64,"pattern":"^[A-Za-z_][A-Za-z0-9_]*$"},
                "symbol":{"type":"string","minLength":1,"maxLength":64,"pattern":"^[A-Za-z_][A-Za-z0-9_]*$"}
            }),
            Some(json!([
                {"required":["query"],"not":{"required":["symbol"]}},
                {"required":["symbol"],"not":{"required":["query"]}}
            ])),
        );
    }
    let prior = tool["description"].as_str().unwrap_or_default();
    let navigation = if multiple {
        " impact: use exact granted seed paths and maxDepth:1 to review direct named importers. related: use one simple identifier in symbol or query to find verified named export/import locations."
    } else {
        ""
    };
    tool["description"] = json!(format!(
        "{}audit: see evidenced file cycles and import hotspots in a bounded exact 2–8-file JS grant; freshly observed only (omit refresh or use true).{navigation} No resolver, code execution, source excerpts, full graph or outside files.",
        if prior.is_empty() {
            String::new()
        } else {
            format!("{prior} ")
        }
    ));
    tool["inputSchema"] = json!({"type":"object","required":["workspace","action"],
        "additionalProperties":false,"properties":fields,"oneOf":variants});
    tool
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Edge<'a> {
    from: &'a str,
    to: &'a str,
    line: usize,
    name: String,
}

struct Review<'a> {
    selected: Vec<&'a str>,
    edges: Vec<Edge<'a>>,
    exports: BTreeMap<(&'a str, String), usize>,
}

fn parse<'a>(
    selected: Vec<&'a str>,
    mut read: impl FnMut(&str) -> Option<Vec<u8>>,
) -> Result<Review<'a>, &'static str> {
    let mut edges = Vec::new();
    let mut exports = BTreeMap::new();
    let mut remaining = MAX_FILES * FILE_CAP as usize;
    for &from in &selected {
        let data = read(from).ok_or(REFUSED)?;
        if data.len() > FILE_CAP as usize
            || data.iter().enumerate().any(|(i, b)| {
                *b < 32
                    && !matches!(*b, b'\t' | b'\n')
                    && !(*b == b'\r' && data.get(i + 1) == Some(&b'\n'))
            })
        {
            return Err(REFUSED);
        }
        remaining = remaining.checked_sub(data.len()).ok_or(REFUSED)?;
        let source = std::str::from_utf8(&data).map_err(|_| REFUSED)?;
        if source.contains(['\u{2028}', '\u{2029}']) {
            // JavaScript treats these as line terminators; Rust Lines does not.
            return Err(REFUSED);
        }
        let mut end = source.len().min(PREFIX_BYTES);
        while !source.is_char_boundary(end) {
            end -= 1;
        }
        let prefix = if end < source.len() {
            // Never parse an incomplete last line as a successful header.
            source[..end].rfind('\n').map_or("", |i| &source[..=i])
        } else {
            source
        };
        let mut leading_names = BTreeSet::new();
        for (i, raw) in prefix.lines().take(PREFIX_LINES).enumerate() {
            let line = raw.trim_matches([' ', '\t']);
            if line.len() > pair::PREFIX_CAP {
                break;
            }
            if line.is_empty() || line.starts_with("//") {
                continue;
            }
            let known = selected
                .iter()
                .copied()
                .filter(|p| *p != from)
                .find_map(|to| {
                    pair::named_literal(line.as_bytes(), pair::names(to).1).map(|name| Edge {
                        from,
                        to,
                        line: i + 1,
                        name: name.to_owned(),
                    })
                });
            if let Some(edge) = known {
                if !leading_names.insert(edge.name.clone()) {
                    return Err(REFUSED);
                }
                edges.push(edge);
                continue;
            }
            if let Some(name) = line
                .strip_prefix("export function ")
                .and_then(|tail| tail.split_once('('))
                .map(|(name, _)| name)
                .filter(|name| {
                    pair::identifier(name)
                        && related::export_header(line.as_bytes(), name).is_some()
                })
            {
                if leading_names.contains(name) {
                    return Err(REFUSED);
                }
                exports.insert((from, name.to_owned()), i + 1);
            }
            // A body, unsupported declaration, unknown module or block comment
            // ends the leading-evidence grammar. Never resume inside arbitrary JS.
            break;
        }
    }
    edges.sort_unstable();
    edges.dedup_by(|a, b| a.from == b.from && a.to == b.to && a.name == b.name);
    Ok(Review {
        selected,
        edges,
        exports,
    })
}

fn option(
    args: &Map<String, Value>,
    key: &str,
    max: usize,
    default: usize,
) -> Result<usize, &'static str> {
    args.get(key)
        .map_or(Some(default), |v| {
            v.as_f64()
                .filter(|v| (1.0..=max as f64).contains(v))
                .map(|v| v.floor() as usize)
        })
        .ok_or(REFUSED)
}

fn reply(workspace: &str, action: &str, note: &str, mut details: Value) -> Value {
    details["ok"] = json!(true);
    details["workspace"] = json!(workspace);
    details["action"] = json!(action);
    details["coverage"] = json!("explicitGrantedSiblingJavaScriptFiles");
    details["completeRepositoryEvidence"] = json!(false);
    details["semanticResolution"] = json!(false);
    details["sourceReturned"] = json!(false);
    json!({"isError":false,"content":[{"type":"text","text":note}],"structuredContent":details})
}

// Ordinary Audit is restricted to ASCII JavaScript siblings, so every
// contender has the same directory prefix. Compare only their eligible
// not-hidden filenames, using the tagged default English tie order.
fn released_audit_label_order(left: &str, right: &str) -> std::cmp::Ordering {
    fn key(byte: u8) -> u8 {
        match byte {
            b'_' => 0,
            b'-' => 1,
            b'.' => 2,
            other => other.to_ascii_lowercase(),
        }
    }
    let left = pair::names(left).1;
    let right = pair::names(right).1;
    left.bytes()
        .map(key)
        .cmp(right.bytes().map(key))
        .then_with(|| right.cmp(left))
}

fn audit(workspace: &str, review: &Review<'_>, limit: usize, file_cap_hit: bool) -> Value {
    let n = review.selected.len();
    let mut adjacency = [[false; MAX_FILES]; MAX_FILES];
    let index = |p| {
        review
            .selected
            .binary_search(&p)
            .expect("only granted edge endpoints")
    };
    for e in &review.edges {
        adjacency[index(e.from)][index(e.to)] = true;
    }
    let mut reachable = adjacency;
    for k in 0..n {
        for i in 0..n {
            for j in 0..n {
                reachable[i][j] |= reachable[i][k] && reachable[k][j];
            }
        }
    }
    let mut used = BTreeSet::new();
    let mut groups = Vec::new();
    for i in 0..n {
        if used.contains(&i) {
            continue;
        }
        let peers = (i..n)
            .filter(|&j| reachable[i][j] && reachable[j][i])
            .collect::<Vec<_>>();
        if peers.len() > 1 {
            used.extend(peers.iter().copied());
            groups.push(
                peers
                    .into_iter()
                    .map(|j| review.selected[j])
                    .collect::<Vec<_>>(),
            );
        }
    }
    groups.sort_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
    let cycles = groups
        .iter()
        .take(limit)
        .map(|s| json!({"modules":s,"size":s.len()}))
        .collect::<Vec<_>>();
    let mut degrees = review
        .selected
        .iter()
        .enumerate()
        .filter_map(|(i, &p)| {
            let incoming = (0..n).filter(|&j| adjacency[j][i]).count();
            let outgoing = (0..n).filter(|&j| adjacency[i][j]).count();
            (incoming + outgoing > 0).then_some((2 * incoming + outgoing, incoming, outgoing, p))
        })
        .collect::<Vec<_>>();
    degrees.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.3.cmp(b.3)));
    // Keep the established hotspot membership at the output cap. Only
    // re-order the already selected rows, never the review input or graph.
    let shown = degrees.len().min(limit);
    degrees[..shown].sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(b.1.cmp(&a.1))
            .then_with(|| released_audit_label_order(a.3, b.3))
    });
    let hotspots = degrees[..shown]
        .iter()
        .map(|&(score, incoming, outgoing, path)| {
            json!({
                "path":path,"language":"javascript","test":pair::test_name(path),"score":score,
                "incoming":incoming,"outgoing":outgoing
            })
        })
        .collect::<Vec<_>>();
    let links = adjacency.iter().flatten().filter(|&&e| e).count();
    let truncated = file_cap_hit || groups.len() > limit || degrees.len() > limit;
    let mut response = reply(
        workspace,
        AUDIT,
        "Scoped import review of the already granted JavaScript files. The shown cycles and hotspots are file-level leading-literal evidence, not a complete audit.",
        json!({
            "architecture":{"strategy":"bounded-leading-literal-file-graph","analyzedFileCount":n,
                "analyzedEdgeCount":links,"truncated":truncated},
            "relationshipTypes":if links == 0 {json!({})} else {json!({"IMPORTS":links})},
            "cycles":cycles,"hotspots":hotspots,"truncated":truncated,
            "summary":{"analyzedFiles":n,"edges":links,"cycles":groups.len(),"hotspots":degrees.len()},
            "notInspected":["workspaceTree","moduleResolution","runtimeRelationships","validationChecks"],
            "next":"Read the exact granted files in evidenced cycles; absent edges are not proof of no dependency."
        }),
    );
    // Stock ranks multiple modules using index-wide edge counts. Provide only
    // the unambiguous single module of the files actually read for this Audit,
    // never repo-wide symbol/edge counts or unobserved files at maxFiles.
    if let Some((first, rest)) = review.selected.split_first() {
        let module = crate::released_architecture::module_name(first);
        if rest.iter().all(|p| crate::released_architecture::module_name(p) == module) {
            let tests = review.selected.iter().filter(|p| pair::test_name(p)).count();
            response["structuredContent"]["modules"] = json!([{
                "name": module, "fileCount": n, "testFileCount": tests,
                "languages": {"javascript": n}
            }]);
        }
    }
    response
}

fn impact(workspace: &str, review: &Review<'_>, seeds: Vec<&str>, limit: usize) -> Value {
    let mut impacted = seeds
        .iter()
        .map(|s| json!({"path":s,"depth":0,"reason":"seed"}))
        .collect::<Vec<_>>();
    let mut visible = seeds.iter().copied().collect::<BTreeSet<_>>();
    let edges = review
        .edges
        .iter()
        .filter(|e| seeds.contains(&e.to))
        .collect::<Vec<_>>();
    let mut seen = visible.clone();
    let mut tests = Vec::new();
    for e in &edges {
        if seen.insert(e.from) && impacted.len() < limit {
            visible.insert(e.from);
            impacted.push(json!({"path":e.from,"depth":1,"reason":format!("imports:{}",e.to)}));
            if pair::test_name(e.from) {
                tests.push(e.from);
            }
        }
    }
    let links = edges
        .into_iter()
        .filter(|e| visible.contains(e.from))
        .map(|e| (e.from, e.to))
        .collect::<BTreeSet<_>>();
    let truncated = seen.len() > impacted.len() || links.len() > limit;
    let links = links
        .into_iter()
        .take(limit)
        .map(|(from, to)| json!({"from":from,"to":to}))
        .collect::<Vec<_>>();
    reply(
        workspace,
        pair::ACTION,
        "Direct literal importers from the already granted files. No transitive or runtime impact is inferred.",
        json!({
            "seeds":seeds,"maxDepth":1,"impactedPaths":impacted,"impactedPathCount":seen.len(),
            "importEdges":links,"affectedTests":tests,"affectedTestsBasis":"importerFilenameOnly",
            "truncated":truncated,
            "next":"Review the exact seed and any shown direct importers; missing edges are unknown."
        }),
    )
}

fn related_files(
    workspace: &str,
    review: &Review<'_>,
    name: &str,
    limit: usize,
) -> Result<Value, &'static str> {
    let matches = review
        .edges
        .iter()
        .filter_map(|e| {
            if e.name != name {
                return None;
            }
            let line = review.exports.get(&(e.to, name.to_owned()))?;
            Some((e, *line))
        })
        .collect::<Vec<_>>();
    let mut files = BTreeMap::new();
    let mut exporters = BTreeSet::new();
    for (e, line) in &matches {
        exporters.insert(e.to);
        files.entry(e.to).or_insert_with(|| {
            json!({"path":e.to,"language":"javascript",
            "test":pair::test_name(e.to),"line":line,"reasons":[format!("exact-symbol:{name}")]})
        });
    }
    for (e, _) in &matches {
        files.entry(e.from).or_insert_with(|| json!({"path":e.from,"language":"javascript",
            "test":pair::test_name(e.from),"line":e.line,"reasons":[format!("direct-named-import:{name}")]}));
    }
    if files.is_empty() {
        return Err(REFUSED);
    }
    let visible = exporters
        .iter()
        .copied()
        .chain(files.keys().copied().filter(|p| !exporters.contains(p)))
        .take(limit)
        .collect::<Vec<_>>();
    let relations = matches.iter().filter(|(e,_)| visible.contains(&e.from) && visible.contains(&e.to))
        .map(|(e,line)| json!({"exportedFrom":e.to,"importedBy":e.from,"exportLine":line,"importLine":e.line}))
        .collect::<Vec<_>>();
    Ok(reply(
        workspace,
        related::ACTION,
        "Verified named export and import locations in the already granted files, with no body excerpts or ranking.",
        json!({
            "query":name,"strategy":"bounded-leading-named-import-export",
            "files":visible.iter().map(|p|&files[p]).collect::<Vec<_>>(),"relations":relations,
            "matchCount":files.len(),"truncated":files.len()>visible.len(),"rankingPerformed":false,
            "next":"Use the exact returned paths and line numbers for a scoped range read."
        }),
    ))
}

pub(crate) fn call(
    args: &Map<String, Value>,
    workspace: &str,
    paths: &BTreeSet<String>,
    read: impl FnMut(&str) -> Option<Vec<u8>>,
) -> Result<Value, &'static str> {
    if !handles(paths, args) || args.get("workspace").and_then(Value::as_str) != Some(workspace) {
        return Err(REFUSED);
    }
    let op = action(args).ok_or(REFUSED)?;
    let extras: &[&str] = match op {
        AUDIT => &["maxFiles", "refresh"],
        pair::ACTION => &["paths", "maxDepth"],
        related::ACTION => &["query", "symbol"],
        _ => return Err(REFUSED),
    };
    if args.keys().any(|k| {
        !matches!(k.as_str(), "action" | "workspace" | "maxResults")
            && !extras.contains(&k.as_str())
    }) {
        return Err(REFUSED);
    }
    let limit = option(args, "maxResults", 1000, 50)?.min(MAX_RESULTS);
    match op {
        AUDIT => {
            if args.get("refresh").is_some_and(|v| v != &Value::Bool(true)) {
                return Err(REFUSED);
            }
            let count = option(args, "maxFiles", 20_000, paths.len())?.min(paths.len());
            let review = parse(paths.iter().take(count).map(String::as_str).collect(), read)?;
            Ok(audit(workspace, &review, limit, count < paths.len()))
        }
        pair::ACTION => {
            if args.get("maxDepth").and_then(Value::as_f64) != Some(1.0) {
                return Err(REFUSED);
            }
            let mut seen = BTreeSet::new();
            let requested = args
                .get("paths")
                .and_then(Value::as_array)
                .filter(|a| (1..=paths.len().min(limit)).contains(&a.len()))
                .ok_or(REFUSED)?;
            let seeds = requested
                .iter()
                .map(|v| {
                    v.as_str()
                        .filter(|p| paths.contains(*p) && seen.insert(*p))
                        .ok_or(REFUSED)
                })
                .collect::<Result<Vec<_>, _>>()?;
            let review = parse(paths.iter().map(String::as_str).collect(), read)?;
            Ok(impact(workspace, &review, seeds, limit))
        }
        related::ACTION => {
            let name = match (args.get("symbol"), args.get("query")) {
                (Some(v), None) | (None, Some(v)) => {
                    v.as_str().filter(|p| pair::identifier(p)).ok_or(REFUSED)?
                }
                _ => return Err(REFUSED),
            };
            let review = parse(paths.iter().map(String::as_str).collect(), read)?;
            related_files(workspace, &review, name, limit)
        }
        _ => Err(REFUSED),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> BTreeSet<String> {
        [
            "src/catalog.js",
            "src/main.js",
            "src/store.js",
            "src/ui.test.js",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect()
    }

    fn call_fixture(req: Value) -> Value {
        let data = BTreeMap::from([
            (
                "src/catalog.js",
                "// fixed fixture\nimport { store } from './store.js';\nexport function lookup(item) {\n private_catalog_body();\n}\n",
            ),
            (
                "src/main.js",
                "import { lookup } from './catalog.js';\nconst body = 'opaque';\n",
            ),
            (
                "src/store.js",
                "import { lookup } from './catalog.js';\nexport function store(items) {\n}\n",
            ),
            (
                "src/ui.test.js",
                "import { lookup } from './catalog.js';\nimport { store } from './store.js';\n",
            ),
        ]);
        let mut opened = Vec::new();
        let result = call(req.as_object().unwrap(), "fixture", &scope(), |p| {
            opened.push(p.to_owned());
            data.get(p).map(|s| s.as_bytes().to_vec())
        })
        .unwrap();
        assert_eq!(opened.len(), opened.iter().collect::<BTreeSet<_>>().len());
        assert!(opened.iter().all(|p| scope().contains(p)));
        let out = &result["structuredContent"];
        assert_eq!(out["completeRepositoryEvidence"], false);
        assert_eq!(out["sourceReturned"], false);
        assert!(!result.to_string().contains("private_catalog_body"));
        out.clone()
    }

    #[test]
    fn audit_hotspot_presentation_keeps_original_membership_at_the_cap() {
        let selected = vec![
            "src/Beta.js",
            "src/alpha.js",
            "src/z-util.js",
            "src/z_util.js",
        ];
        let edges = (0..selected.len())
            .map(|i| Edge {
                from: selected[i],
                to: selected[(i + 1) % selected.len()],
                line: 1,
                name: "synthetic".to_owned(),
            })
            .collect();
        let review = Review {
            selected,
            edges,
            exports: BTreeMap::new(),
        };
        let names = |value: &Value| {
            value["structuredContent"]["hotspots"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| row["path"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        let full = audit("fixture", &review, 4, false);
        assert_eq!(
            names(&full),
            [
                "src/alpha.js",
                "src/Beta.js",
                "src/z_util.js",
                "src/z-util.js"
            ]
        );
        assert_eq!(
            names(&audit("fixture", &review, 2, false)),
            ["src/alpha.js", "src/Beta.js"]
        );
        assert_eq!(names(&audit("fixture", &review, 1, false)), ["src/Beta.js"]);
        assert_eq!(full["structuredContent"]["relationshipTypes"]["IMPORTS"], 4);
        assert_eq!(
            full["structuredContent"]["architecture"]["analyzedFileCount"],
            4
        );
        assert_eq!(
            released_audit_label_order("src/peer.js", "src/Peer.js"),
            std::cmp::Ordering::Less
        );
        assert_eq!(
            released_audit_label_order("src/peer-1.js", "src/peer.1.js"),
            std::cmp::Ordering::Less
        );
    }

    #[test]
    fn one_authorized_review_group_supports_audit_impact_and_related() {
        let audit_out = call_fixture(json!({"workspace":"fixture","action":"audit"}));
        assert_eq!(
            audit_out["cycles"],
            json!([{"modules":["src/catalog.js","src/store.js"],"size":2}])
        );
        assert_eq!(audit_out["summary"]["edges"], 5);
        assert_eq!(audit_out["architecture"]["analyzedFileCount"], 4);
        let capped = call_fixture(
            json!({"workspace":"fixture","action":"audit","maxFiles":2,"maxResults":1}),
        );
        assert_eq!(capped["architecture"]["analyzedFileCount"], 2);
        assert_eq!(capped["cycles"], json!([]));
        assert_eq!(capped["truncated"], true);
        let impact_out = call_fixture(json!({"workspace":"fixture","action":"impact",
            "paths":["src/catalog.js","src/store.js"],"maxDepth":1,"maxResults":3}));
        assert_eq!(impact_out["truncated"], true);
        assert_eq!(impact_out["impactedPathCount"], 4);
        assert_eq!(impact_out["impactedPaths"][2]["path"], "src/main.js");
        let related_out =
            call_fixture(json!({"workspace":"fixture","action":"related","query":"lookup"}));
        assert_eq!(related_out["matchCount"], 4);
        assert_eq!(related_out["files"][0]["line"], 3);
        assert_eq!(related_out["files"][0]["path"], "src/catalog.js");
        assert_eq!(related_out["relations"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn lead_grammar_never_resumes_after_unsupported_javascript() {
        let paths = BTreeSet::from(["src/catalog.js".to_owned(), "src/store.js".to_owned()]);
        for hidden in [
            "/*\nimport { store } from './store.js';\n*/\n",
            "const doc = `\nimport { store } from './store.js';\n`;\n",
            "import { external } from 'external';\nimport { store } from './store.js';\n",
            "import { store } from '../store.js';\n",
            "import { store } from './store';\n",
            "import { store as local } from './store.js';\n",
        ] {
            let r = parse(paths.iter().map(String::as_str).collect(), |p| {
                Some(if p == "src/catalog.js" {
                    hidden.as_bytes().to_vec()
                } else {
                    vec![]
                })
            })
            .unwrap();
            assert!(r.edges.is_empty(), "{hidden}");
        }
        for bad in [
            "// template opener\u{2028}const x = `\nimport { store } from './store.js';\n`;",
            "import { store } from './store.js';\nimport { store } from './store.js';",
        ] {
            let r = parse(paths.iter().map(String::as_str).collect(), |p| {
                Some(if p == "src/catalog.js" {
                    bad.as_bytes().to_vec()
                } else {
                    vec![]
                })
            });
            assert!(r.is_err(), "{bad}");
        }
    }

    #[test]
    fn gate_before_read_and_separate_old_pair_navigation() {
        let invalid = BTreeSet::from([
            "src/a.js".into(),
            "src/sub/nested.js".into(),
            "src/z.js".into(),
        ]);
        assert!(!available(&invalid));
        let protected = BTreeSet::from(["src/a.js".into(), "src/z_secret.js".into()]);
        assert!(!available(&protected));
        for req in [
            json!({"workspace":"other","action":"audit"}),
            json!({"workspace":"fixture","action":"audit","refresh":false}),
            json!({"workspace":"fixture","action":"audit","paths":["src/catalog.js"]}),
            json!({"workspace":"fixture","action":"impact","maxDepth":2,"paths":["src/catalog.js"]}),
            json!({"workspace":"fixture","action":"impact","maxDepth":1,"paths":["src/not-granted.js"]}),
            json!({"workspace":"fixture","action":"related","query":"lookup","symbol":"lookup"}),
        ] {
            assert_eq!(
                call(req.as_object().unwrap(), "fixture", &scope(), |_| panic!(
                    "invalid must not read"
                )),
                Err(REFUSED)
            );
        }
        let pair = BTreeSet::from(["src/catalog.js".into(), "src/store.js".into()]);
        let req = json!({"action":"related"});
        assert!(!handles(&pair, req.as_object().unwrap()));
        let req = json!({"action":"audit"});
        assert!(handles(&pair, req.as_object().unwrap()));
    }
}
