//! Produce the shipped CycloneDX graph from the two locked npm graphs,
//! the verified dashboard inventory and manifest-derived native components.
//! No file names, commands, or output destinations are accepted here.
use super::Result;
use serde_json::{Map, Value, json};
use std::{
    collections::HashMap,
    io::{self, Read, Write},
};

const LIMIT: usize = 32 * 1024 * 1024;

fn field<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("SBOM is missing {key} evidence.").into())
}

fn rows<'a>(value: &'a Value, key: &str) -> Result<&'a [Value]> {
    value[key]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| format!("SBOM is missing {key} evidence.").into())
}

// serde_json's preserve_order map keeps the first insertion position when
// replacing a duplicate component, matching the order of the original SBOM.
struct Graph {
    parent: String,
    components: Map<String, Value>,
    edges: Map<String, Value>,
}

impl Graph {
    fn targets(&mut self, owner: &str) -> &mut Vec<Value> {
        self.edges
            .entry(owner)
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .expect("only dependency arrays enter the edge map")
    }

    fn merge(&mut self, root: &Value, graph: &Value, root_ref: Option<&str>) -> Result<()> {
        // References in npm documents are local; the same reference can mean
        // different versions in the desktop and root installations.
        let mut refs = HashMap::new();
        for (i, component) in std::iter::once(root)
            .chain(rows(graph, "components")?)
            .enumerate()
        {
            let local = field(component, "bom-ref")?;
            let purl = component["purl"].as_str().filter(|p| !p.is_empty());
            if purl.is_some() && field(component, "version").is_err() {
                return Err("SBOM component lacks version-qualified identity.".into());
            }
            let reference = if i == 0 { root_ref } else { None }
                .or(purl)
                .unwrap_or(local);
            refs.insert(local, reference);
            if reference != self.parent {
                let mut entry = component.clone();
                entry["bom-ref"] = reference.into();
                self.components.insert(reference.to_owned(), entry);
            }
        }
        for entry in rows(graph, "dependencies")? {
            let local = field(entry, "ref")?;
            let owner = refs
                .get(local)
                .ok_or_else(|| format!("SBOM dependency owner is absent: {local}"))?;
            let edges = self.targets(owner);
            if entry["dependsOn"].is_null() {
                continue;
            }
            for target in rows(entry, "dependsOn")? {
                let id = target.as_str().ok_or("Invalid SBOM dependency name.")?;
                let resolved = refs
                    .get(id)
                    .ok_or_else(|| format!("SBOM dependency target is absent: {id}"))?;
                edges.push(Value::from(*resolved));
            }
        }
        let child = refs[field(root, "bom-ref")?];
        if child != self.parent {
            let parent = self.parent.clone();
            self.targets(&parent).push(Value::from(child));
        }
        Ok(())
    }

    fn append(&mut self, component: &Value) -> Result<()> {
        let id = field(component, "bom-ref")?;
        let parent = component["properties"]
            .as_array()
            .and_then(|props| props.iter().find(|p| p["name"] == "rel.ai.bundledIn"))
            .and_then(|p| p["value"].as_str())
            .unwrap_or(&self.parent)
            .to_owned();
        self.components.insert(id.to_owned(), component.clone());
        let edges = self.targets(&parent);
        if !edges.iter().any(|v| v == id) {
            edges.push(Value::from(id));
        }
        Ok(())
    }
}

fn assemble(mut input: Value) -> Result<Value> {
    let mut document = input
        .get_mut("root")
        .map(Value::take)
        .ok_or("SBOM root graph is missing.")?;
    let root = &document["metadata"]["component"];
    let parent = field(root, "purl")
        .or_else(|_| field(root, "bom-ref"))?
        .to_owned();
    let mut graph = Graph {
        parent,
        components: Map::new(),
        edges: Map::new(),
    };
    graph.merge(root, &document, None)?;
    let desktop = &input["desktop"];
    graph.merge(
        &desktop["metadata"]["component"],
        desktop,
        Some("rel.ai:desktop-package"),
    )?;
    let renderer = json!({
        "type": "application", "name": "Rel.AI dashboard renderer",
        "bom-ref": field(&input, "rendererReference")?
    });
    graph.merge(&renderer, &input["renderer"], None)?;

    // Sort and deduplicate merged graph edges before appending the native
    // inventory in its original manifest order.
    for entry in graph.edges.values_mut() {
        let targets = entry
            .as_array_mut()
            .ok_or("Invalid SBOM dependency array.")?;
        targets.sort_unstable_by(|a, b| {
            a.as_str()
                .unwrap_or_default()
                .encode_utf16()
                .cmp(b.as_str().unwrap_or_default().encode_utf16())
        });
        targets.dedup();
    }
    for component in rows(&input, "native")? {
        graph.append(component)?;
    }
    let version = field(&input, "electronVersion")?;
    let reference = format!("pkg:generic/electron@{version}");
    graph.append(&json!({
        "type": "application", "name": "electron", "version": version,
        "purl": reference, "bom-ref": reference,
        "licenses": [{"license": {"id": "MIT"}}],
        "externalReferences": [{"type": "vcs", "url": "https://github.com/electron/electron"}],
        "properties": [{"name":"rel.ai.shippedAs", "value":"Electron desktop runtime distribution"}]
    }))?;

    document["metadata"]["component"]["bom-ref"] = graph.parent.into();
    document["components"] = Value::Array(graph.components.into_iter().map(|(_, c)| c).collect());
    document["dependencies"] = Value::Array(
        graph
            .edges
            .into_iter()
            .map(|(owner, targets)| json!({ "ref": owner, "dependsOn": targets }))
            .collect(),
    );
    Ok(document)
}

pub(super) fn run() -> Result<()> {
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > LIMIT {
        return Err("SBOM input exceeds 32 MiB.".into());
    }
    let document = assemble(serde_json::from_slice(&bytes)?)?;
    let mut output = serde_json::to_vec_pretty(&document)?;
    output.push(b'\n');
    if output.len() > LIMIT {
        return Err("SBOM output exceeds 32 MiB.".into());
    }
    io::stdout().lock().write_all(&output)?;
    Ok(())
}
