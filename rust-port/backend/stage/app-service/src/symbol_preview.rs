//! Bounded Rust declaration/name-match lookup over literal, supplied fixtures.
//! This module has no workspace/index discovery, filesystem, network, LSP,
//! semantic resolution, or process authority. Slot names are not paths.
use crate::inspect_preview::granted_outline;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub const MAX_FRAME: usize = 128 * 1024;
pub(crate) const MAX_SOURCE: usize = 8 * 1024;
pub(crate) const MAX_ALL_SOURCES: usize = 16 * 1024;
pub(crate) const MAX_OUTPUT: usize = 48 * 1024;
const DEFAULT_RESULTS: usize = 16;
pub(crate) const MAX_RESULTS: usize = 24;

struct Slot {
    label: &'static str,
    path: &'static str,
    test: bool,
}

const SLOTS: &[Slot] = &[
    Slot {
        label: "library",
        path: "src/lib.rs",
        test: false,
    },
    Slot {
        label: "worker",
        path: "src/worker.rs",
        test: false,
    },
    Slot {
        label: "tests",
        path: "tests/outline_smoke.rs",
        test: true,
    },
];

pub(crate) struct Source<'a> {
    pub path: &'a str,
    pub text: &'a str,
    pub test: bool,
}

struct Evidence<'a> {
    source: &'a Source<'a>,
    hash: String,
    parsed: Value,
}

pub(crate) struct SymbolQuery<'a> {
    symbol: &'a str,
    simple: &'a str,
    limit: usize,
}

pub(crate) struct SymbolFacts {
    pub projection: Value,
    pub file_evidence: Vec<Value>,
}

#[derive(Clone, Copy)]
struct Definition<'a> {
    evidence: &'a Evidence<'a>,
    name: &'a str,
    qualified: &'a str,
    kind: &'a str,
    line: u64,
    column: u64,
    end_line: u64,
    end_column: u64,
}
impl<'a> Definition<'a> {
    fn from(evidence: &'a Evidence<'a>, row: &'a Value) -> Option<Self> {
        Some(Self {
            evidence,
            name: row["name"].as_str()?,
            qualified: row["qualifiedName"].as_str()?,
            kind: row["kind"].as_str()?,
            line: row["startLine"].as_u64()?,
            column: row["startColumn"].as_u64()?,
            end_line: row["endLine"].as_u64()?,
            end_column: row["endColumn"].as_u64()?,
        })
    }

    fn as_value(self) -> Value {
        json!({"name":self.name,"qualifiedName":self.qualified,"kind":self.kind,"path":self.evidence.source.path,
            "line":self.line,"column":self.column,"endLine":self.end_line,"endColumn":self.end_column,
            "language":"rust","test":self.evidence.source.test,"sourceSha256":self.evidence.hash})
    }
}

#[derive(Clone, Copy)]
struct Call<'a> {
    evidence: &'a Evidence<'a>,
    name: &'a str,
    line: u64,
    column: u64,
}
impl<'a> Call<'a> {
    fn from(evidence: &'a Evidence<'a>, row: &'a Value) -> Option<Self> {
        if row["role"] != "call" {
            return None;
        }
        Some(Self {
            evidence,
            name: row["name"].as_str()?,
            line: row["line"].as_u64()?,
            column: row["column"].as_u64()?,
        })
    }
    fn as_value(self) -> Value {
        json!({"path":self.evidence.source.path,"line":self.line,"column":self.column,
            "language":"rust","test":self.evidence.source.test,"classification":"call"})
    }
}

fn identifier(segment: &str) -> bool {
    segment
        .as_bytes()
        .first()
        .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
        && segment
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

fn symbols(input: &Value) -> Result<(&str, &str), &'static str> {
    let query = input
        .as_str()
        .map(|raw| raw.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}'))
        .filter(|term| !term.is_empty() && term.len() <= 128)
        .ok_or("Expected a bounded Rust identifier.")?;
    let normalized = query.replace("::", ".");
    if !normalized.split('.').all(identifier) {
        return Err("Expected a Rust identifier or qualified identifier.");
    }
    // Keep the release's distinction between the exact spelling used for
    // preferred definitions and the simple suffix used for call-name matches.
    let simple = query
        .rsplit(['.', ':'])
        .next()
        .ok_or("Expected a Rust identifier.")?;
    Ok((query, simple))
}

fn prepare_sources(input: &Value) -> Result<Vec<Source<'_>>, &'static str> {
    let supplied = input
        .as_object()
        .filter(|obj| !obj.is_empty() && obj.len() <= SLOTS.len())
        .ok_or("Expected one to three named Rust fixture sources.")?;
    if supplied
        .keys()
        .any(|field| !SLOTS.iter().any(|slot| slot.label == field))
    {
        return Err("Only the library, worker, and tests fixture slots may be supplied.");
    }
    SLOTS
        .iter()
        .filter_map(|slot| {
            supplied.get(slot.label).map(|value| {
                let text = value
                    .as_str()
                    .ok_or("Expected UTF-8 source in each fixture slot.")?;
                Ok(Source {
                    path: slot.path,
                    text,
                    test: slot.test,
                })
            })
        })
        .collect()
}

pub(crate) fn query<'a>(
    symbol: &'a Value,
    max_results: Option<&Value>,
) -> Result<SymbolQuery<'a>, &'static str> {
    let (symbol, simple) = symbols(symbol)?;
    let limit = match max_results {
        None => DEFAULT_RESULTS,
        Some(value) => value
            .as_u64()
            .filter(|n| (1..=MAX_RESULTS as u64).contains(n))
            .ok_or("maxResults must be an integer from 1 to 24.")? as usize,
    };
    Ok(SymbolQuery {
        symbol,
        simple,
        limit,
    })
}

pub fn preview(input: &Value) -> Result<Value, &'static str> {
    let fields = input
        .as_object()
        .filter(|obj| {
            obj.keys()
                .all(|key| matches!(key.as_str(), "symbol" | "sources" | "maxResults"))
        })
        .ok_or("Unexpected symbol preview fields.")?;
    let query = query(
        fields.get("symbol").ok_or("Expected a Rust identifier.")?,
        fields.get("maxResults"),
    )?;
    let sources = prepare_sources(
        fields
            .get("sources")
            .ok_or("Expected Rust fixture sources.")?,
    )?;
    let SymbolFacts {
        mut projection,
        file_evidence,
    } = lookup(query, &sources)?;
    projection["fileCount"] = json!(file_evidence.len());
    projection["workspace"] = json!("fixture");
    projection["scope"] = json!("providedRustFixtures");
    bounded(&projection)?;
    Ok(projection)
}

pub(crate) fn lookup(
    query: SymbolQuery<'_>,
    sources: &[Source<'_>],
) -> Result<SymbolFacts, &'static str> {
    let SymbolQuery {
        symbol,
        simple,
        limit,
    } = query;
    if !(1..=3).contains(&sources.len()) {
        return Err("Expected one to three Rust sources.");
    }
    let mut sum = 0;
    for source in sources {
        if source.text.len() > MAX_SOURCE || source.text.contains('\0') {
            return Err("Expected bounded UTF-8 in each Rust source.");
        }
        sum += source.text.len();
        if sum > MAX_ALL_SOURCES {
            return Err("Combined Rust fixture source exceeds 16 KiB.");
        }
    }
    let mut files = Vec::with_capacity(sources.len());
    for source in sources {
        let parsed = granted_outline(source.text).map_err(|_|"A Rust source could not be parsed completely; lookup returned no partial evidence.")?;
        files.push(Evidence {
            source,
            hash: format!("{:x}", Sha256::digest(source.text.as_bytes())),
            parsed,
        });
    }
    files.sort_by_key(|evidence| evidence.source.path);
    let mut definitions = vec![];
    let mut calls = vec![];
    for file in &files {
        for row in file.parsed["symbols"]
            .as_array()
            .ok_or("Rust definition evidence unavailable.")?
        {
            let definition =
                Definition::from(file, row).ok_or("Invalid Rust definition evidence.")?;
            if definition.name == simple || definition.qualified == symbol {
                definitions.push(definition);
            }
        }
        for row in file.parsed["calls"]
            .as_array()
            .ok_or("Rust call evidence unavailable.")?
        {
            let call = Call::from(file, row).ok_or("Invalid Rust call evidence.")?;
            if call.name == simple {
                calls.push(call);
            }
        }
    }
    definitions.sort_by_key(|row| (row.qualified != symbol, row.evidence.source.path, row.line));
    calls.sort_by_key(|row| (row.evidence.source.path, row.line));
    let definition_count = definitions.len();
    let call_count = calls.len();
    let output = json!({
        "ok":true,"action":"symbol","symbol":symbol,"fileCount":files.len(),
        "completeRepositoryEvidence":false,"semanticResolution":false,"syntacticCalleesOnly":true,"literalTextReturned":false,
        "effectiveMaxResults":limit,"definitionCount":definition_count,"callCount":call_count,
        "definitions":definitions.into_iter().take(limit).map(Definition::as_value).collect::<Vec<_>>(),
        "calls":calls.into_iter().take(limit).map(Call::as_value).collect::<Vec<_>>(),
        "definitionResultsTruncated":definition_count>limit,"callResultsTruncated":call_count>limit,
    });
    let file_evidence = files
        .iter()
        .map(|file| {
            json!({
                "path":file.source.path,"sha256":file.hash,"bytes":file.source.text.len(),
            })
        })
        .collect();
    Ok(SymbolFacts {
        projection: output,
        file_evidence,
    })
}

pub(crate) fn bounded(output: &Value) -> Result<(), &'static str> {
    if serde_json::to_vec(output)
        .map_err(|_| "Rust symbol evidence could not be encoded.")?
        .len()
        > MAX_OUTPUT
    {
        return Err("Rust symbol output exceeds 48 KiB; no partial evidence was returned.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuses_unknown_slots_and_partial_parse_without_result_rows() {
        for input in [
            json!({"symbol":"scan","sources":{"library":"fn scan() {}","/tmp/x.rs":"fn scan() {}"}}),
            json!({"symbol":"scan","sources":{"library":"fn scan() {}","worker":"fn invalid("}}),
            json!({"symbol":"scan()","sources":{"library":"fn scan() {}"}}),
            json!({"symbol":"paths::../scan","sources":{"library":"fn scan() {}"}}),
            json!({"symbol":"scan","sources":{"library":"fn scan() {}"},"query":"git grep"}),
        ] {
            assert!(preview(&input).is_err());
        }
    }

    #[test]
    fn qualified_matches_rank_first_without_claiming_semantic_call_resolution() {
        let request = json!({"symbol":"Trait.scan","sources":{"library":"fn scan() {}","worker":
            "trait Trait { fn scan() { scan(); } }","tests":"fn wrap() { scan(); }"},"maxResults":1});
        let response = preview(&request).unwrap();
        assert_eq!(response["definitions"][0]["qualifiedName"], "Trait.scan");
        assert_eq!(response["definitionCount"], 2);
        assert_eq!(response["callCount"], 2);
        assert_eq!(response["calls"][0]["path"], "src/worker.rs");
        assert_eq!(response["callResultsTruncated"], true);
        assert_eq!(response["semanticResolution"], false);
    }
}
