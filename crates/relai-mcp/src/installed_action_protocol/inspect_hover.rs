//! The real Inspect owner controls the query, picks the only permitted anchor,
//! and chooses the public answer. Index rows, URI resolution and the existing
//! language-server session remain opaque slots in the admitted host turn.
use super::{ActionResult, VERSION, inspect_symbol};
use crate::frames::write_stdio_reply;
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{BufRead, Read, Write};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LocationAction {
    Hover,
    Definition,
    Implementation,
    References,
}

impl LocationAction {
    fn name(self) -> &'static str {
        match self {
            Self::Hover => "hover",
            Self::Definition => "definition",
            Self::Implementation => "implementation",
            Self::References => "references",
        }
    }
}

const DENIED: &str = "NATIVE_INSPECT_LOCATION_UNAVAILABLE";
pub(super) const MISSING: &str =
    "No concrete symbol location was available for language-server resolution.";
pub(super) const NO_PROVIDER: &str = "No code-intelligence provider could answer this request.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Host<T> {
    version: u8,
    request_id: String,
    readiness: Reply<T>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply<T> {
    ordinal: usize,
    observation: T,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Observation {
    Failed,
    Provider {
        available: bool,
        provider: Option<String>,
        status: bool,
        detail: bool,
        // Display rows never cross this boundary. A successful location-list
        // answer always carries a count, including the empty vector.
        locations: Option<u32>,
    },
}

pub(super) fn valid_provider_id(provider: &str) -> bool {
    !provider.is_empty()
        && provider.len() <= 80
        && provider
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

pub(super) fn evidence(
    primary: &str,
    supporting: Vec<&str>,
    fallback: bool,
    status: bool,
    reason: Option<&str>,
) -> Value {
    let mut body = json!({
        "mode":if primary=="relai-native" && supporting.is_empty() {"native"} else {"hybrid"},
        "primary":primary,"supporting":supporting,
        "authority":match primary {"relai-native"=>"repository-structural","none"=>"none",_=>"language-server"},
        "fallbackUsed":fallback,
    });
    if status {
        body["providerStatus"] = json!(true);
    }
    if let Some(reason) = reason {
        body["fallbackReason"] = json!(reason);
    }
    body
}

// The existing 24 KiB Inspect channel also carries typed provider facts.
pub(super) fn observe_provider<T: serde::de::DeserializeOwned>(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    ordinal: usize,
    slot: Option<&Value>,
) -> Result<T, &'static str> {
    let frame = json!({"version":VERSION,"requestId":id,"readinessRequest":{
        "ordinal":ordinal,"anchor":if slot.is_none() {"explicit"} else {"definition"},"slot":slot
    }});
    if !write_stdio_reply(output, &frame, true).map_err(|_| DENIED)? {
        return Err(DENIED);
    }
    read_observation(input, id, ordinal)
}

pub(super) fn read_observation<T: serde::de::DeserializeOwned>(
    input: &mut impl BufRead,
    id: &str,
    ordinal: usize,
) -> Result<T, &'static str> {
    const FRAME_MAX: u64 = 24 * 1024;
    let mut bytes = Vec::new();
    let n = input
        .by_ref()
        .take(FRAME_MAX + 1)
        .read_until(b'\n', &mut bytes)
        .map_err(|_| DENIED)?;
    if n as u64 > FRAME_MAX || !bytes.ends_with(b"\n") {
        return Err(DENIED);
    }
    let reply: Host<T> = serde_json::from_slice(&bytes).map_err(|_| DENIED)?;
    if reply.version != VERSION || reply.request_id != id || reply.readiness.ordinal != ordinal {
        return Err(DENIED);
    }

    Ok(reply.readiness.observation)
}

// No arbitrary path or coordinates can come back from this executable.
// "explicit" indexes the admitted request, "definition" indexes the first
// owner-selected row.  A provider failure is not a Node action fallback.
pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    symbol: Option<&[u16]>,
    limit: usize,
    sources: usize,
    explicit: bool,
    action: LocationAction,
) -> ActionResult {
    if !(1..=1000).contains(&limit) || sources == 0 || (symbol.is_none() && !explicit) {
        return Err(DENIED);
    }
    // References gives a supplied symbol priority over the location and
    // deduplicates provider rows. It consumes this same one-use location turn.
    if action == LocationAction::References {
        return super::inspect_references::run(
            input, output, id, alias, symbol, limit, sources, explicit,
        );
    }
    let native = if let Some(requested) = symbol {
        let result = inspect_symbol::run(input, output, id, alias, requested, limit, sources)?;
        if result["ok"] != true {
            return Ok(json!({"ok":false,"workspace":alias,"indexResult":result}));
        }
        Some(result)
    } else {
        None
    };
    let slot = if explicit {
        None
    } else {
        native.as_ref().and_then(|v| v["definitions"].get(0))
    };
    let ordinal = if native.is_some() {
        sources.checked_add(1).ok_or(DENIED)?
    } else {
        0
    };
    let (available, provider, status, reason, locations) = if explicit || slot.is_some() {
        match observe_provider::<Observation>(input, output, id, ordinal, slot)? {
            Observation::Failed => {
                return Ok(json!({"ok":false,"workspace":alias,"providerFailed":true}));
            }
            Observation::Provider {
                available,
                provider,
                status,
                detail,
                locations,
            } => {
                if provider.as_ref().is_some_and(|p| !valid_provider_id(p))
                    || (available && (provider.is_none() || detail))
                    || locations.is_some() != (available && action != LocationAction::Hover)
                {
                    return Err(DENIED);
                }
                (
                    available,
                    provider,
                    status,
                    detail.then_some("provider-detail"),
                    locations,
                )
            }
        }
    } else {
        (false, None, false, Some(MISSING), None)
    };
    let result = if available {
        let source = provider.as_deref().ok_or(DENIED)?;
        let support = if native.is_some() {
            vec!["relai-native"]
        } else {
            vec![]
        };
        let native_count = native
            .as_ref()
            .and_then(|n| n["definitions"].as_array())
            .map_or(0, Vec::len);
        let mut answer = json!({"ok":true,"workspace":alias,"action":action.name(),
            "intelligence":evidence(source,support,false,status,None)});
        match action {
            LocationAction::References => return Err(DENIED),
            LocationAction::Hover => {
                answer["hover"] = json!(true);
                answer["definitions"] = json!(native_count);
            }
            LocationAction::Implementation => {
                // Keep ordered locations, including duplicates and empty answers.
                // Unlike Definition, the public result has no nativeDefinitions.
                answer["implementationCount"] = json!(locations.ok_or(DENIED)?);
            }
            LocationAction::Definition => {
                // Definition differs from references: preserve every provider
                // row in order, even duplicates. The caller's maxResults was
                // applied to the structural index, never to the LSP vector.
                answer["definitionCount"] = json!(locations.ok_or(DENIED)?);
                answer["nativeDefinitions"] = json!(native_count);
            }
        }
        answer
    } else {
        let support = provider.as_deref().into_iter().collect();
        if native.is_some() {
            json!({"ok":true,"workspace":alias,"action":action.name(),"fallbackResultKind":"symbol",
              "intelligence":evidence("relai-native",support,true,status,reason)})
        } else {
            json!({"ok":false,"error":reason.unwrap_or(NO_PROVIDER),
              "intelligence":evidence("none",support,true,status,None)})
        }
    };
    Ok(json!({"ok":true,"workspace":alias,"indexResult":native,"result":result}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    fn exercise(explicit: bool, symbol: bool, rows: Vec<Value>) -> (ActionResult, Vec<Value>) {
        query(LocationAction::Hover, explicit, symbol, rows)
    }

    fn query(
        action: LocationAction,
        explicit: bool,
        symbol: bool,
        rows: Vec<Value>,
    ) -> (ActionResult, Vec<Value>) {
        let mut input = Vec::new();
        for (ordinal, observation) in rows.into_iter().enumerate() {
            let frame = json!({"version":VERSION,"requestId":"hover","readiness":{"ordinal":ordinal,"observation":observation}});
            input.extend(frame.to_string().bytes());
            input.push(b'\n');
        }
        let mut output = Vec::new();
        let name: Vec<u16> = "add".encode_utf16().collect();
        let result = run(
            &mut Cursor::new(input),
            &mut output,
            "hover",
            "project",
            symbol.then_some(&name),
            20,
            1,
            explicit,
            action,
        );
        let calls = output
            .split(|b| *b == b'\n')
            .filter(|v| !v.is_empty())
            .map(|v| serde_json::from_slice::<Value>(v).unwrap()["readinessRequest"].clone())
            .collect();
        (result, calls)
    }
    fn source(hits: bool) -> Value {
        let defs = if hits { vec![1] } else { vec![] };
        json!({"kind":"source","generation":11,"definitions":defs,"definitionCount":defs.len(),
              "references":[],"referenceCount":0,"callCount":0})
    }
    #[test]
    fn index_then_explicit_or_first_definition_no_second_owner() {
        let provider = json!({"kind":"provider","available":true,"provider":"typescript-native","status":true,"detail":false});
        for explicit in [false, true] {
            let (result, calls) = exercise(
                explicit,
                true,
                vec![source(true), json!({"kind":"sealed"}), provider.clone()],
            );
            let body = result.unwrap();
            assert_eq!(calls.len(), 3);
            assert_eq!(
                calls[2]["anchor"],
                if explicit { "explicit" } else { "definition" }
            );
            assert_eq!(
                calls[2]["slot"],
                if explicit { Value::Null } else { json!([0, 0]) }
            );
            assert_eq!(body["result"]["definitions"], 1);
            assert_eq!(
                body["result"]["intelligence"]["supporting"],
                json!(["relai-native"])
            );
            assert_eq!(
                body["result"]["intelligence"]["primary"],
                "typescript-native"
            );
        }
        let (result, calls) = exercise(true, false, vec![provider]);
        assert_eq!(calls.len(), 1);
        assert_eq!(
            result.unwrap()["result"]["intelligence"]["supporting"],
            json!([])
        );
    }
    #[test]
    fn definition_preserves_lsp_cardinality_and_project_scoped_native_fallback() {
        let action = LocationAction::Definition;
        let answer = |n| json!({"kind":"provider","available":true,"provider":"typescript-native","status":true,"detail":false,"locations":n});
        for n in [0, 2, 1001] {
            let (result, calls) = query(action, true, false, vec![answer(n)]);
            let reply = result.unwrap();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0]["anchor"], "explicit");
            assert_eq!(reply["result"]["action"], "definition");
            assert_eq!(reply["result"]["definitionCount"], n);
            assert_eq!(reply["result"]["nativeDefinitions"], 0);
            assert_eq!(
                reply["result"]["intelligence"]["authority"],
                "language-server"
            );
            assert!(reply["result"].get("hover").is_none());
        }
        let (result, calls) = query(
            action,
            false,
            true,
            vec![source(true), json!({"kind":"sealed"}), answer(2)],
        );
        let reply = result.unwrap();
        assert_eq!(calls[2]["slot"], json!([0, 0]));
        assert_eq!(reply["result"]["nativeDefinitions"], 1);
        assert_eq!(reply["result"]["definitionCount"], 2);
        let (result, calls) = query(
            action,
            false,
            true,
            vec![source(false), json!({"kind":"sealed"})],
        );
        let reply = result.unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(reply["result"]["action"], "definition");
        assert_eq!(reply["result"]["fallbackResultKind"], "symbol");
        assert_eq!(reply["result"]["intelligence"]["fallbackReason"], MISSING);
        let no_provider = json!({"kind":"provider","available":false,"provider":"typescript-native","status":true,"detail":true});
        let (result, _) = query(
            action,
            true,
            true,
            vec![source(true), json!({"kind":"sealed"}), no_provider.clone()],
        );
        assert_eq!(
            result.unwrap()["result"]["intelligence"]["fallbackReason"],
            "provider-detail"
        );
        let (result, _) = query(action, true, false, vec![no_provider]);
        assert_eq!(result.unwrap()["result"]["ok"], false);
        for bad in [
            json!({"kind":"provider","available":true,"provider":"typescript-native","status":true,"detail":false}),
            json!({"kind":"provider","available":false,"provider":null,"status":false,"detail":false,"locations":1}),
            json!({"kind":"provider","available":true,"provider":"typescript-native","status":true,"detail":false,"locations":-1}),
            json!({"kind":"provider","available":true,"provider":"typescript-native","status":true,"detail":false,"locations":2,"uri":"file:///private"}),
        ] {
            assert!(query(action, true, false, vec![bad]).0.is_err());
        }
        assert!(exercise(true, false, vec![answer(1)]).0.is_err());
    }

    #[test]
    fn implementation_keeps_the_ordered_vector_distinct_from_definition_and_symbol() {
        let action = LocationAction::Implementation;
        let answer = |n| json!({"kind":"provider","available":true,"provider":"typescript-native","status":true,"detail":false,"locations":n});
        for count in [0, 2, 1001] {
            let (result, calls) = query(action, true, false, vec![answer(count)]);
            let body = result.unwrap();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0]["anchor"], "explicit");
            assert_eq!(body["result"]["action"], "implementation");
            assert_eq!(body["result"]["implementationCount"], count);
            assert_eq!(
                body["result"]["intelligence"]["authority"],
                "language-server"
            );
            for key in [
                "hover",
                "definitions",
                "definitionCount",
                "nativeDefinitions",
            ] {
                assert!(body["result"].get(key).is_none());
            }
        }
        let (result, calls) = query(
            action,
            false,
            true,
            vec![source(true), json!({"kind":"sealed"}), answer(2)],
        );
        let body = result.unwrap();
        assert_eq!(calls[2]["slot"], json!([0, 0]));
        assert_eq!(body["result"]["implementationCount"], 2);
        assert!(body["result"].get("nativeDefinitions").is_none());
        let (result, calls) = query(
            action,
            false,
            true,
            vec![source(false), json!({"kind":"sealed"})],
        );
        let body = result.unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(body["result"]["action"], "implementation");
        assert_eq!(body["result"]["fallbackResultKind"], "symbol");
        assert_eq!(body["result"]["intelligence"]["fallbackReason"], MISSING);
        assert!(query(action, true, false, vec![answer(-1)]).0.is_err());
        let mut fractional = answer(2);
        fractional["locations"] = json!(1.5);
        assert!(query(action, true, false, vec![fractional]).0.is_err());
    }

    #[test]
    fn no_anchor_or_provider_preserves_only_the_existing_structural_contract() {
        let (result, calls) = exercise(false, true, vec![source(false), json!({"kind":"sealed"})]);
        let body = result.unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(body["result"]["fallbackResultKind"], "symbol");
        assert_eq!(body["result"]["intelligence"]["fallbackReason"], MISSING);
        let unavailable = json!({"kind":"provider","available":false,"provider":null,"status":false,"detail":true});
        let (result, _) = exercise(true, false, vec![unavailable.clone()]);
        assert_eq!(result.unwrap()["result"]["ok"], false);
        let (result, _) = exercise(
            true,
            true,
            vec![source(true), json!({"kind":"sealed"}), unavailable],
        );
        assert_eq!(
            result.unwrap()["result"]["intelligence"]["authority"],
            "repository-structural"
        );
        for invalid in [
            json!({"kind":"provider","available":true,"status":true,"detail":false}),
            json!({"kind":"provider","provider":"x","available":true,"status":true,"detail":false,"path":"untrusted"}),
            json!({"kind":"provider","provider":"not a provider","available":false,"status":false,"detail":false}),
        ] {
            assert!(exercise(true, false, vec![invalid]).0.is_err());
        }
        assert!(exercise(false, false, vec![]).0.is_err());
    }
}
