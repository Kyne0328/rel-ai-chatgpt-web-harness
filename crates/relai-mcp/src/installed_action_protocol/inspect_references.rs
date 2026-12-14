//! References owns the symbol/location choice. The same Rust action requests
//! the admitted indexed pages or a single explicit provider lookup, never
//! both. The provider retains the actual locations, paths and source text.
use super::{ActionResult, VERSION, inspect_hover, inspect_symbol};
use crate::frames::write_stdio_reply;
use serde::Deserialize;
use serde_json::json;
use std::io::{BufRead, Write};

const DENIED: &str = "NATIVE_INSPECT_REFERENCES_UNAVAILABLE";
const PAGE: u32 = 1024;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Observation {
    Failed,
    Provider {
        available: bool,
        provider: Option<String>,
        status: bool,
        detail: bool,
        locations: u32,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LocationPage {
    keys: Vec<u32>,
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    symbol: Option<&[u16]>,
    limit: usize,
    sources: usize,
    explicit: bool,
) -> ActionResult {
    if let Some(name) = symbol {
        return inspect_symbol::query(
            input,
            output,
            id,
            alias,
            inspect_symbol::Query::References(name),
            limit,
            sources,
        );
    }
    if !explicit || sources == 0 || !(1..=1000).contains(&limit) {
        return Err(DENIED);
    }
    let Observation::Provider {
        available,
        provider,
        status,
        detail,
        locations,
    } = inspect_hover::observe_provider::<Observation>(input, output, id, 0, None)?
    else {
        return Ok(json!({"ok":false,"workspace":alias,"providerFailed":true}));
    };
    if provider
        .as_deref()
        .is_some_and(|p| !inspect_hover::valid_provider_id(p))
    {
        return Err(DENIED);
    }
    if !available {
        if locations != 0 {
            return Err(DENIED);
        }
        return Ok(json!({"ok":false,"workspace":alias,
            "error":if detail {"provider-detail"} else {inspect_hover::NO_PROVIDER},
            "intelligence":inspect_hover::evidence("none",provider.as_deref().into_iter().collect(),true,status,None)}));
    }
    let source = provider.as_deref().ok_or(DENIED)?;
    if detail {
        return Err(DENIED);
    }
    // An LSP lookup, unlike an indexed query, is complete even when its
    // result exceeds maxResults. Page only the private equality IDs. The
    // first occurrence of each identity wins, including across page seams.
    let mut items = Vec::new();
    for offset in (0..locations).step_by(PAGE as usize) {
        let ordinal = 1 + (offset / PAGE) as usize;
        let request = json!({"version":VERSION,"requestId":id,
            "readinessRequest":{"ordinal":ordinal,"offset":offset}});
        if !write_stdio_reply(output, &request, true).map_err(|_| DENIED)? {
            return Err(DENIED);
        }
        let page = inspect_hover::read_observation::<LocationPage>(input, id, ordinal)?;
        if page.keys.len() != (locations - offset).min(PAGE) as usize {
            return Err(DENIED);
        }
        for (position, key) in page.keys.into_iter().enumerate() {
            // Host identity interning is dense across this one response.
            match (key as usize).cmp(&items.len()) {
                std::cmp::Ordering::Equal => items.push(offset + position as u32),
                std::cmp::Ordering::Greater => return Err(DENIED),
                std::cmp::Ordering::Less => (),
            }
        }
    }
    Ok(json!({"ok":true,"workspace":alias,"action":"references",
        "items":items,"matchCount":items.len(),"referenceCount":items.len(),"callCount":0,"truncated":false,
        "intelligence":inspect_hover::evidence(source,vec![],false,status,None)}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::io::Cursor;

    fn provider(n: u32) -> Value {
        json!({"kind":"provider","available":true,"provider":"typescript-native","status":true,
            "detail":false,"locations":n})
    }

    fn exercise(symbol: Option<&str>, rows: Vec<Value>) -> (ActionResult, Vec<Value>) {
        let data = rows
            .into_iter()
            .enumerate()
            .map(|(ordinal, observation)| {
                let row = json!({"version":VERSION,"requestId":"refs",
                "readiness":{"ordinal":ordinal,"observation":observation}});
                format!("{row}\n")
            })
            .collect::<String>();
        let mut output = Vec::new();
        let name = symbol.map(|s| s.encode_utf16().collect::<Vec<_>>());
        let body = run(
            &mut Cursor::new(data.into_bytes()),
            &mut output,
            "refs",
            "ws",
            name.as_deref(),
            1,
            1,
            true,
        );
        let requests = output
            .split(|c| *c == b'\n')
            .filter(|row| !row.is_empty())
            .map(|row| serde_json::from_slice::<Value>(row).unwrap()["readinessRequest"].clone())
            .collect();
        (body, requests)
    }

    #[test]
    fn a_named_symbol_wins_even_with_explicit_location() {
        let (answer, requests) = exercise(
            Some("Class.a"),
            vec![
                json!({"kind":"source","generation":7,"definitions":[0],"definitionCount":1,
                "references":[3],"referenceCount":2,"callCount":1}),
                json!({"kind":"sealed"}),
            ],
        );
        let answer = answer.unwrap();
        assert_eq!(answer["items"], json!([[0, 0]]));
        assert_eq!(answer["referenceCount"], 2);
        assert_eq!(answer["truncated"], true);
        assert_eq!(requests.len(), 2);
        assert!(
            requests
                .iter()
                .all(|r| r["simple"] == "a" && r.get("anchor").is_none())
        );
        let (answer, requests) = exercise(Some("bad/path"), vec![]);
        assert_eq!(answer.unwrap()["invalid"], "identifier");
        assert!(requests.is_empty());
    }

    #[test]
    fn explicit_provider_preserves_all_first_occurrences_across_windows() {
        let (answer, requests) = exercise(
            None,
            vec![
                provider(PAGE + 3),
                json!({"keys":(0..PAGE).collect::<Vec<_>>()}),
                json!({"keys":[0,PAGE,1]}),
            ],
        );
        let answer = answer.unwrap();
        assert_eq!(
            requests[0],
            json!({"ordinal":0,"anchor":"explicit","slot":null})
        );
        assert_eq!(requests[2], json!({"ordinal":2,"offset":PAGE}));
        assert_eq!(answer["items"][PAGE as usize], PAGE + 1);
        assert_eq!(answer["matchCount"], PAGE + 1);
        assert_eq!(answer["referenceCount"], PAGE + 1);
        assert_eq!(answer["callCount"], 0);
        assert_eq!(answer["truncated"], false);
        assert_eq!(answer["intelligence"]["authority"], "language-server");
        assert_eq!(
            exercise(None, vec![provider(0)]).0.unwrap()["items"],
            json!([])
        );
    }

    #[test]
    fn unavailable_provider_and_bad_identity_pages_never_supply_rows() {
        let mut missing = provider(0);
        missing["available"] = json!(false);
        missing["detail"] = json!(true);
        let (answer, requests) = exercise(None, vec![missing]);
        let answer = answer.unwrap();
        assert_eq!(answer["ok"], false);
        assert_eq!(answer["error"], "provider-detail");
        assert_eq!(answer["intelligence"]["primary"], "none");
        assert!(answer.get("items").is_none());
        assert_eq!(requests.len(), 1);
        for page in [
            json!({"keys":[]}),
            json!({"keys":[1]}),
            json!({"keys":[0,1]}),
            json!({"keys":[0],"path":"wrong"}),
        ] {
            assert!(exercise(None, vec![provider(1), page]).0.is_err());
        }
        assert!(exercise(None, vec![provider(1)]).0.is_err());
    }
}
