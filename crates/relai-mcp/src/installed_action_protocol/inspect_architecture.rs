//! Installed Architecture owns graph analysis, selection and public policy.
//! The authenticated index worker retains path/manifest labels and peer snapshots;
//! no path, source text, command or new lookup key is accepted by this owner.
use super::{
    ActionResult, VERSION,
    inspect_hover::{evidence, read_observation},
};
use crate::frames::write_stdio_reply;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    io::{BufRead, Write},
};

const DENIED: &str = "NATIVE_INSPECT_ARCHITECTURE_UNAVAILABLE";
const FAILED: &str = "ARCHITECTURE_OBSERVATION_FAILED";
const MAX_NODES: usize = 5000;
const MAX_EDGES: usize = 20000;
const FILE_WINDOW: usize = 48;
const EDGE_WINDOW: usize = 256;
const LABEL_WINDOW: usize = 128;
const NEXT: &str = "Use entryPoints for repository bootstrap, hotspots for high-impact review, and modules/layers/cycles/communities to choose the smallest source boundary before reading code.";
const MULTI_NEXT: &str = "Use source-qualified entry points and hotspots to choose the smallest attached source boundary before reading code.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct File {
    order: usize,
    local: usize,
    global: usize,
    module: usize,
    module_class: usize,
    language: usize,
    language_class: usize,
    test: bool,
    symbols: u32,
    incoming: u32,
    outgoing: u32,
    routes: u32,
    links: u32,
    executable: bool,
    explicit: bool,
    root: bool,
    directory: bool,
    leaf: Leaf,
}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Leaf {
    Main,
    Server,
    Cli,
    Worker,
    Bootstrap,
    Start,
    App,
    Index,
    #[serde(rename = "")]
    Other,
}

impl File {
    // Exact quarter points keep stable comparisons for both file rankings.
    fn importance(&self) -> u64 {
        8 * u64::from(self.incoming)
            + 4 * u64::from(self.outgoing)
            + u64::from(self.symbols)
            + 12 * u64::from(self.routes)
            + 4 * u64::from(self.links)
    }
    fn entry(&self) -> Option<(u64, Vec<String>)> {
        if !self.executable {
            return None;
        }
        let mut score = 0;
        let mut reasons = Vec::new();
        if self.explicit {
            score += 20;
            reasons.push("package-entry".into());
        }
        let (leaf, weight) = match self.leaf {
            Leaf::Main => ("main", 8),
            Leaf::Server => ("server", 8),
            Leaf::Cli => ("cli", 8),
            Leaf::Worker => ("worker", 8),
            Leaf::Bootstrap => ("bootstrap", 8),
            Leaf::Start => ("start", 8),
            Leaf::App => ("app", 5),
            Leaf::Index => ("index", 2),
            Leaf::Other => ("", 0),
        };
        if weight > 0 {
            score += weight;
            reasons.push(format!("entry-name:{leaf}"));
        }
        if self.root {
            score += 3;
            reasons.push("repository-root".into());
        }
        if self.routes > 0 {
            score += 2 * self.routes.min(3);
            reasons.push(format!("routes:{}", self.routes));
        }
        if self.incoming == 0 && self.outgoing > 0 {
            score += 4;
            reasons.push("no-incoming-dependencies".into());
        }
        if self.directory {
            score += 2;
            reasons.push("entry-directory".into());
        }
        if self.test {
            score = score.saturating_sub(12);
        }
        (score > 0).then_some((u64::from(score), reasons))
    }
}

#[derive(Deserialize)]
struct Edge(usize, Option<usize>, String);
impl Edge {
    fn weight(&self) -> usize {
        match self.2.as_str() {
            "HTTP_CALLS" => 5,
            "CALLS" => 4,
            "INHERITS" | "IMPLEMENTS" => 3,
            "IMPORTS" | "EMITS" => 2,
            _ => 1,
        }
    }
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Observation {
    Graph {
        generation: u64,
        total: usize,
        nodes: usize,
        edges: usize,
        truncated: bool,
    },
    Files {
        rows: Vec<File>,
    },
    Edges {
        rows: Vec<Edge>,
    },
    Continue,
    Names {
        classes: Vec<usize>,
    },
    Sealed,
    Failed,
}
type Reply = Result<Observation, &'static str>;

#[derive(Default)]
struct Module {
    files: Vec<usize>,
    symbols: u64,
    tests: usize,
    incoming: usize,
    outgoing: usize,
    internal: usize,
    languages: BTreeMap<usize, usize>,
    dependencies: Vec<usize>,
}

struct Graph {
    files: Vec<File>,
    modules: Vec<Module>,
    neighbours: Vec<Vec<(usize, usize)>>,
    language_classes: BTreeMap<usize, usize>,
}

impl Graph {
    fn new(
        files: Vec<File>,
        edges: Vec<Edge>,
        relationships: &mut BTreeMap<String, usize>,
    ) -> Result<Self, &'static str> {
        let mut modules: Vec<_> = (0..files.len()).map(|_| Module::default()).collect();
        let mut languages = BTreeMap::<usize, usize>::new();
        let mut orders = BTreeSet::new();
        for (slot, file) in files.iter().enumerate() {
            if [
                file.order,
                file.local,
                file.module,
                file.module_class,
                file.language,
                file.language_class,
            ]
            .iter()
            .any(|v| *v >= files.len())
                || !orders.insert(file.order)
                || languages
                    .insert(file.language, file.language_class)
                    .is_some_and(|prior| prior != file.language_class)
            {
                return Err(DENIED);
            }
            let group = &mut modules[file.module];
            if group
                .files
                .first()
                .is_some_and(|first| files[*first].module_class != file.module_class)
            {
                return Err(DENIED);
            }
            group.files.push(slot);
            group.symbols += u64::from(file.symbols);
            group.tests += usize::from(file.test);
            *group.languages.entry(file.language).or_default() += 1;
        }
        while modules.last().is_some_and(|m| m.files.is_empty()) {
            modules.pop();
        }
        if modules.iter().any(|m| m.files.is_empty()) {
            return Err(DENIED);
        }
        let mut neighbours = vec![Vec::new(); files.len()];
        let mut dependencies = BTreeSet::new();
        for edge in edges {
            if edge.0 >= files.len()
                || edge.1.is_some_and(|id| id >= files.len())
                || !(1..=48).contains(&edge.2.len())
                || !edge.2.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')
            {
                return Err(DENIED);
            }
            *relationships.entry(edge.2.clone()).or_default() += 1;
            let Some(target) = edge.1 else {
                continue;
            };
            let weight = edge.weight();
            neighbours[edge.0].push((target, weight));
            neighbours[target].push((edge.0, weight));
            let from = files[edge.0].module;
            let to = files[target].module;
            if from == to {
                modules[from].internal += 1;
            } else {
                modules[from].outgoing += 1;
                modules[to].incoming += 1;
                if dependencies.insert((from, to)) {
                    modules[from].dependencies.push(to);
                }
            }
        }
        Ok(Self {
            files,
            modules,
            neighbours,
            language_classes: languages,
        })
    }

    fn module_class(&self, i: usize) -> usize {
        self.files[self.modules[i].files[0]].module_class
    }

    fn representatives(&self, rows: &[usize], limit: usize) -> Vec<usize> {
        let mut sorted = rows.to_vec();
        sorted.sort_by_key(|&i| (Reverse(self.files[i].importance()), self.files[i].local));
        sorted.truncate(limit);
        sorted
    }

    fn module_rows(&self, source: usize, limit: usize) -> Vec<Value> {
        let mut order: Vec<_> = (0..self.modules.len()).collect();
        order.sort_by_key(|&i| {
            let m = &self.modules[i];
            (
                Reverse(m.files.len()),
                Reverse(m.incoming + m.outgoing),
                self.module_class(i),
                m.files[0],
            )
        });
        order.into_iter().take(limit).map(|i|{
            let m=&self.modules[i];
            let mut languages:Vec<_>=m.languages.iter().map(|(&id,&count)|(id,count)).collect();
            languages.sort_by_key(|&(id,count)|(Reverse(count),self.language_classes[&id]));
            json!({"source":source,"name":i,"fileCount":m.files.len(),"symbolCount":m.symbols,
                "testFileCount":m.tests,"incoming":m.incoming,"outgoing":m.outgoing,
                "internalEdges":m.internal,"externalEdges":m.incoming+m.outgoing,"languages":languages,
                "representativeFiles":self.representatives(&m.files,5)})
        }).collect()
    }

    // Iterative Tarjan. A deep chain of 5000 modules must not recurse on the
    // process stack. Dependencies outside the current SCC are already closed
    // when it pops; hence depths are available in the same pass.
    fn dependencies(&self, source: usize) -> (Vec<Value>, Vec<Value>) {
        let n = self.modules.len();
        let mut seen = vec![0; n];
        let mut low = vec![0; n];
        let mut open = vec![false; n];
        let mut stack = Vec::new();
        let mut depths = vec![None; n];
        let mut cycles = Vec::new();
        let mut clock = 0;
        for first in 0..n {
            if seen[first] != 0 {
                continue;
            }
            let mut walk = vec![(first, 0)];
            while let Some(&(at, next)) = walk.last() {
                if next == 0 {
                    clock += 1;
                    low[at] = clock;
                    seen[at] = clock;
                    open[at] = true;
                    stack.push(at);
                }
                if let Some(&target) = self.modules[at].dependencies.get(next) {
                    walk.last_mut().unwrap().1 += 1;
                    if seen[target] == 0 {
                        walk.push((target, 0));
                    } else if open[target] {
                        low[at] = low[at].min(seen[target]);
                    }
                    continue;
                }
                walk.pop();
                if let Some(&(parent, _)) = walk.last() {
                    low[parent] = low[parent].min(low[at]);
                }
                if low[at] != seen[at] {
                    continue;
                }
                let mut group = Vec::new();
                while let Some(member) = stack.pop() {
                    open[member] = false;
                    group.push(member);
                    if member == at {
                        break;
                    }
                }
                let depth = group
                    .iter()
                    .flat_map(|&i| self.modules[i].dependencies.iter())
                    .filter_map(|&target| depths[target])
                    .max()
                    .map_or(0_usize, |d| d + 1);
                for &id in &group {
                    depths[id] = Some(depth);
                }
                if group.len() > 1 {
                    group.sort_unstable();
                    cycles.push(group);
                }
            }
        }
        let mut layers = BTreeMap::<usize, Vec<usize>>::new();
        for (id, depth) in depths.into_iter().enumerate() {
            layers.entry(depth.unwrap()).or_default().push(id);
        }
        cycles.sort_by_key(|ids| (Reverse(ids.len()), self.module_class(ids[0])));
        (
            layers
                .into_iter()
                .map(|(depth, modules)| {
                    json!({"source":source,"depth":depth,
            "role":if depth==0{"foundation"}else{"consumer"},"modules":modules})
                })
                .collect(),
            cycles
                .into_iter()
                .map(|modules| json!({"source":source,"size":modules.len(),"modules":modules}))
                .collect(),
        )
    }

    fn labels(&self) -> Vec<usize> {
        let mut labels: Vec<_> = (0..self.files.len()).collect();
        let mut order = labels.clone();
        order.sort_by_key(|&i| self.files[i].local);
        for _ in 0..8 {
            let mut changed = false;
            for &i in &order {
                let mut scores = BTreeMap::<usize, usize>::new();
                for &(j, weight) in &self.neighbours[i] {
                    *scores.entry(labels[j]).or_default() += weight;
                }
                if let Some((&best, _)) = scores
                    .iter()
                    .min_by_key(|&(&slot, &score)| (Reverse(score), self.files[slot].order))
                    && best != labels[i]
                {
                    labels[i] = best;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        labels
    }

    fn communities(
        &self,
        source: usize,
        limit: usize,
        labels: &[usize],
        classes: Vec<usize>,
    ) -> Result<Vec<Value>, &'static str> {
        let mut groups = Vec::<Vec<usize>>::new();
        let mut seen = BTreeMap::new();
        for (i, label) in labels.iter().enumerate() {
            let index = *seen.entry(label).or_insert_with(|| {
                groups.push(Vec::new());
                groups.len() - 1
            });
            groups[index].push(i);
        }
        groups.retain(|group| group.len() > 1);
        if groups.len() != classes.len() || classes.iter().any(|&class| class >= groups.len()) {
            return Err(DENIED);
        }
        let mut order: Vec<_> = (0..groups.len()).collect();
        order.sort_by_key(|&i| (Reverse(groups[i].len()), classes[i]));
        Ok(order
            .into_iter()
            .take(limit)
            .map(|i| {
                let group = &groups[i];
                let languages = group
                    .iter()
                    .map(|&id| self.files[id].language)
                    .collect::<BTreeSet<_>>();
                json!({"source":source,"name":i,"fileCount":group.len(),"languages":languages,
                "files":self.representatives(group,8)})
            })
            .collect())
    }
}

struct Ranked {
    score: u64,
    global: usize,
    value: Value,
}

impl Graph {
    fn ranked(&self, source: usize, limit: usize) -> (Vec<Ranked>, Vec<Ranked>) {
        let mut entries: Vec<_> = self
            .files
            .iter()
            .enumerate()
            .filter_map(|(id, file)| {
                file.entry()
                    .map(|(score, reasons)| (id, file, score, reasons))
            })
            .collect();
        entries.sort_by_key(|(_, file, score, _)| {
            (Reverse(*score), Reverse(file.outgoing), file.local)
        });
        let mut hot: Vec<_> = self
            .files
            .iter()
            .enumerate()
            .filter(|(_, file)| file.importance() > 0)
            .collect();
        hot.sort_by_key(|(_, file)| {
            (
                Reverse(file.importance()),
                Reverse(file.incoming),
                file.local,
            )
        });
        let entries = entries
            .into_iter()
            .take(limit)
            .map(|(id, file, score, reasons)| Ranked {
                score,
                global: file.global,
                value: json!({"source":source,"slot":id,"score":score,
            "incoming":file.incoming,"outgoing":file.outgoing,"reasons":reasons}),
            })
            .collect();
        let hot=hot.into_iter().take(limit).map(|(id,file)|Ranked{
            score:file.importance(),global:file.global,value:json!({"source":source,"slot":id,
                "score":file.importance() as f64/4.0,"test":file.test,"incoming":file.incoming,
                "outgoing":file.outgoing,"symbolCount":file.symbols,"routeCount":file.routes,"testLinks":file.links})
        }).collect();
        (entries, hot)
    }
}

fn ranked_values(mut rows: Vec<Ranked>, multiple: bool) -> Vec<Value> {
    if multiple {
        rows.sort_by_key(|row| (Reverse(row.score), row.global));
    }
    rows.into_iter().map(|row| row.value).collect()
}

fn collect(
    alias: &str,
    limit: usize,
    sources: usize,
    mut ask: impl FnMut(Value) -> Reply,
) -> ActionResult {
    if !(1..=1000).contains(&limit) || sources == 0 {
        return Err(DENIED);
    }
    let mut index = Vec::new();
    let mut reports = Vec::new();
    let mut modules = Vec::new();
    let mut relationships = BTreeMap::new();
    let mut entries = Vec::new();
    let mut hotspots = Vec::new();
    let mut communities = Vec::new();
    let mut layers = Vec::new();
    let mut cycles = Vec::new();
    let mut module_count = 0;
    let mut files_seen = 0;
    let mut edges_seen = 0;
    let mut total_files = 0_usize;
    let mut truncated = false;
    let cap = limit.min(200);
    for source in 0..sources {
        let Observation::Graph {
            generation,
            total,
            nodes,
            edges,
            truncated: edge_truncated,
        } = ask(json!({"kind":"begin","limit":limit,"source":source}))?
        else {
            return Err(DENIED);
        };
        if generation == 0
            || nodes != total.min(MAX_NODES)
            || edges > MAX_EDGES
            || (nodes == 0 && edges != 0)
            || (edges == MAX_EDGES && !edge_truncated)
        {
            return Err(DENIED);
        }
        index.push(generation);
        let mut files = Vec::new();
        while files.len() < nodes {
            let offset = files.len();
            let Observation::Files { rows } =
                ask(json!({"kind":"files","source":source,"offset":offset}))?
            else {
                return Err(DENIED);
            };
            if rows.len() != (nodes - offset).min(FILE_WINDOW) {
                return Err(DENIED);
            }
            files.extend(rows);
        }
        let mut links = Vec::new();
        while links.len() < edges {
            let offset = links.len();
            let Observation::Edges { rows } =
                ask(json!({"kind":"edges","source":source,"offset":offset}))?
            else {
                return Err(DENIED);
            };
            if rows.len() != (edges - offset).min(EDGE_WINDOW) {
                return Err(DENIED);
            }
            links.extend(rows);
        }
        let graph = Graph::new(files, links, &mut relationships)?;
        let labels = graph.labels();
        let mut offset = 0;
        let names = loop {
            let end = nodes.min(offset + LABEL_WINDOW);
            let reply = ask(
                json!({"kind":"labels","source":source,"offset":offset,"labels":&labels[offset..end]}),
            )?;
            if end == nodes {
                let Observation::Names { classes } = reply else {
                    return Err(DENIED);
                };
                break classes;
            }
            if !matches!(reply, Observation::Continue) {
                return Err(DENIED);
            }
            offset = end;
        };
        communities.extend(graph.communities(source, cap, &labels, names)?);
        let (source_layers, source_cycles) = graph.dependencies(source);
        layers.extend(source_layers);
        cycles.extend(source_cycles);
        let (entry, hot) = graph.ranked(source, cap);
        entries.extend(entry);
        hotspots.extend(hot);
        modules.extend(graph.module_rows(source, cap));
        module_count += graph.modules.len();
        files_seen += nodes;
        edges_seen += edges;
        total_files = total_files.checked_add(total).ok_or(DENIED)?;
        let partial = total > nodes || edge_truncated;
        truncated |= partial;
        reports.push(json!({"source":source+1,"strategy":"bounded-file-graph","totalFileCount":total,
            "analyzedFileCount":nodes,"analyzedEdgeCount":edges,"maxNodes":MAX_NODES,"maxEdges":MAX_EDGES,
            "truncated":partial}));
    }
    if !matches!(ask(json!({"kind":"seal"}))?, Observation::Sealed) {
        return Err(DENIED);
    }
    let multi = sources > 1;
    let mut architecture = json!({"strategy":if multi{"multi-source-bounded-file-graph"}else{"bounded-file-graph"},
      "totalFileCount":total_files,"analyzedFileCount":files_seen,"analyzedEdgeCount":edges_seen,
      "maxNodes":MAX_NODES*sources,"maxEdges":MAX_EDGES*sources,"truncated":truncated});
    if multi {
        architecture["sources"] = Value::Array(reports);
    }
    let summary = json!({"files":total_files,"analyzedFiles":files_seen,"edges":edges_seen,"modules":module_count,
        "cycles":cycles.len(),"communities":communities.len(),"entryPoints":entries.len(),"hotspots":hotspots.len()});
    Ok(
        json!({"ok":true,"workspace":alias,"action":"architecture","index":index,
        "architecture":architecture,"relationshipTypes":relationships,"modules":modules,
        "entryPoints":ranked_values(entries,multi),"hotspots":ranked_values(hotspots,multi),"layers":layers,
        "cycles":cycles,"communities":communities,"summary":summary,"truncated":truncated,
        "next":if multi{MULTI_NEXT}else{NEXT},"intelligence":evidence("relai-native",vec![],false,false,None)}),
    )
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    limit: usize,
    sources: usize,
) -> Result<(Value, usize), &'static str> {
    let mut ordinal = 0usize;
    let result = collect(alias, limit, sources, |mut step| {
        step["ordinal"] = json!(ordinal);
        let frame = json!({"version":VERSION,"requestId":id,"readinessRequest":step});
        if !write_stdio_reply(output, &frame, true).map_err(|_| DENIED)? {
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
    let body = match result {
        Err(FAILED) => json!({"ok":false,"workspace":alias,"failed":true}),
        other => other?,
    };
    Ok((body, ordinal))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(id: usize) -> Value {
        json!({"order":id,"local":id,"global":id,"module":id,"moduleClass":id,"language":0,"languageClass":0,
            "test":false,"symbols":1,"incoming":0,"outgoing":0,"routes":0,"links":0,"executable":true,
            "explicit":false,"root":false,"directory":false,"leaf":""})
    }

    fn observations() -> Vec<Value> {
        let mut main = file(0);
        main["leaf"] = json!("main");
        main["explicit"] = json!(true);
        main["outgoing"] = json!(2);
        let mut library = file(1);
        library["incoming"] = json!(1);
        library["outgoing"] = json!(2);
        library["routes"] = json!(1);
        let mut test = file(2);
        test["test"] = json!(true);
        test["leaf"] = json!("index");
        test["root"] = json!(true);
        test["incoming"] = json!(1);
        test["links"] = json!(1);
        vec![
            json!({"kind":"graph","generation":23,"nodes":3,"total":3,"edges":4,"truncated":false}),
            json!({"kind":"files","rows":[main,library,test]}),
            json!({"kind":"edges","rows":[[0,1,"IMPORTS"],[1,0,"CALLS"],[1,2,"TESTS"],[0,null,"HANDLES"]]}),
            json!({"kind":"names","classes":[0]}),
        ]
    }

    fn execute(
        mut facts: Vec<Value>,
        limit: usize,
        sources: usize,
    ) -> Result<(Value, usize), &'static str> {
        facts.push(json!({"kind":"sealed"}));
        let mut input = Vec::new();
        for (ordinal, row) in facts.into_iter().enumerate() {
            let frame = json!({"version":VERSION,"requestId":"architecture","readiness":{"ordinal":ordinal,"observation":row}});
            input.extend(serde_json::to_vec(&frame).unwrap());
            input.push(b'\n');
        }
        let mut output = Vec::new();
        let result = run(
            &mut input.as_slice(),
            &mut output,
            "architecture",
            "demo",
            limit,
            sources,
        );
        for (ordinal, row) in output
            .split(|&byte| byte == b'\n')
            .filter(|row| !row.is_empty())
            .enumerate()
        {
            assert!(row.len() + 1 <= 1024);
            let request = serde_json::from_slice::<Value>(row).unwrap();
            assert_eq!(request["readinessRequest"]["ordinal"], ordinal);
        }
        result
    }

    #[test]
    fn ranked_entries_layers_cycles_and_communities_use_all_modules() {
        let (result, next) = execute(observations(), 1, 1).unwrap();
        assert_eq!(next, 5);
        assert_eq!(
            result["summary"],
            json!({"files":3,"analyzedFiles":3,"edges":4,"modules":3,"cycles":1,"communities":1,"entryPoints":1,"hotspots":1})
        );
        assert_eq!(result["modules"][0]["name"], 1);
        assert_eq!(result["entryPoints"][0]["score"], 32);
        assert_eq!(
            result["entryPoints"][0]["reasons"],
            json!([
                "package-entry",
                "entry-name:main",
                "no-incoming-dependencies"
            ])
        );
        assert_eq!(result["hotspots"][0]["score"], 7.25);
        assert_eq!(result["layers"][0]["modules"], json!([2]));
        assert_eq!(result["layers"][1]["modules"], json!([0, 1]));
        assert_eq!(result["cycles"][0]["size"], 2);
        assert_eq!(result["communities"][0]["files"], json!([1, 2, 0]));
        assert_eq!(result["relationshipTypes"]["HANDLES"], 1);
        assert_eq!(result["truncated"], false);
        assert_eq!(result["intelligence"]["fallbackUsed"], false);
    }

    #[test]
    fn per_source_limit_and_global_icu_order_are_distinct() {
        let mut rows = observations();
        rows[1]["rows"][0]["global"] = json!(7);
        rows.extend(observations());
        rows[4]["truncated"] = json!(true);
        let (result, next) = execute(rows, 1, 2).unwrap();
        assert_eq!(next, 9);
        assert_eq!(result["entryPoints"][0]["source"], 1);
        assert_eq!(result["entryPoints"][1]["source"], 0);
        assert_eq!(result["summary"]["modules"], 6);
        assert_eq!(result["relationshipTypes"]["TESTS"], 2);
        assert_eq!(result["architecture"]["sources"][0]["truncated"], false);
        assert_eq!(result["truncated"], true);
    }

    #[test]
    fn empty_and_failed_are_different() {
        let facts = vec![
            json!({"kind":"graph","generation":1,"nodes":0,"total":0,"edges":0,"truncated":false}),
            json!({"kind":"names","classes":[]}),
        ];
        let (result, n) = execute(facts, 200, 1).unwrap();
        assert_eq!(n, 3);
        assert_eq!(result["summary"]["files"], 0);
        assert_eq!(result["layers"], json!([]));
        let (failed, n) = execute(vec![json!({"kind":"failed"})], 200, 1).unwrap();
        assert_eq!(n, 1);
        assert_eq!(failed, json!({"workspace":"demo","ok":false,"failed":true}));
    }

    #[test]
    fn invalid_graph_or_unsealed_exchange_cannot_return_partial_analysis() {
        for (row, path, value) in [
            (0, "/nodes", json!(5001)),
            (0, "/generation", json!(0)),
            (1, "/rows/1/order", json!(2)),
            (1, "/rows/2/module", json!(3)),
            (1, "/rows/0/leaf", json!("../../file")),
            (2, "/rows/2/1", json!(3)),
            (2, "/rows/0/2", json!("invalid")),
            (3, "/classes", json!([])),
        ] {
            let mut rows = observations();
            *rows[row].pointer_mut(path).unwrap() = value;
            assert!(execute(rows, 1, 1).is_err(), "{path}");
        }
        let mut rows = observations();
        rows.push(json!({"kind":"continue"}));
        assert!(execute(rows, 1, 1).is_err());
    }

    #[test]
    fn longest_dependency_chain_is_iterative() {
        let files = (0..MAX_NODES)
            .map(|i| serde_json::from_value(file(i)).unwrap())
            .collect();
        let edges = (1..MAX_NODES)
            .map(|i| Edge(i - 1, Some(i), "CALLS".to_owned()))
            .collect();
        let graph = Graph::new(files, edges, &mut BTreeMap::new()).unwrap();
        let (layers, cycles) = graph.dependencies(0);
        assert!(cycles.is_empty());
        assert_eq!(layers.len(), MAX_NODES);
        assert_eq!(layers[0]["modules"], json!([MAX_NODES - 1]));
        assert_eq!(layers[MAX_NODES - 1]["modules"], json!([0]));
    }
}
