//! The real Inspect owner controls the query, picks the only permitted anchor,
//! and chooses the public answer. Index rows, URI resolution and the existing
//! language-server session remain opaque slots in the admitted host turn.
use super::{ActionResult, VERSION, inspect_symbol};
use crate::frames::write_stdio_reply;
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{BufRead, Read, Write};

const DENIED: &str = "NATIVE_INSPECT_HOVER_UNAVAILABLE";
const MISSING: &str = "No concrete symbol location was available for language-server resolution.";
const NO_PROVIDER: &str = "No code-intelligence provider could answer this request.";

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
    },
}

fn evidence(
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
    const FRAME_MAX: u64 = 24 * 1024;
    let frame = json!({"version":VERSION,"requestId":id,"readinessRequest":{
        "ordinal":ordinal,"anchor":if slot.is_none() {"explicit"} else {"definition"},"slot":slot
    }});
    if !write_stdio_reply(output, &frame, true).map_err(|_| DENIED)? {
        return Err(DENIED);
    }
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
) -> ActionResult {
    if !(1..=1000).contains(&limit) || sources == 0 || (symbol.is_none() && !explicit) {
        return Err(DENIED);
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
    let (available, provider, status, reason) = if explicit || slot.is_some() {
        match observe_provider::<Observation>(input, output, id, ordinal, slot)? {
            Observation::Failed => {
                return Ok(json!({"ok":false,"workspace":alias,"providerFailed":true}));
            }
            Observation::Provider {
                available,
                provider,
                status,
                detail,
            } => {
                if provider.as_ref().is_some_and(|p| {
                    p.is_empty()
                        || p.len() > 80
                        || !p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                }) || (available && (provider.is_none() || detail))
                {
                    return Err(DENIED);
                }
                (
                    available,
                    provider,
                    status,
                    detail.then_some("provider-detail"),
                )
            }
        }
    } else {
        (false, None, false, Some(MISSING))
    };
    let result = if available {
        let source = provider.as_deref().ok_or(DENIED)?;
        let support = if native.is_some() {
            vec!["relai-native"]
        } else {
            vec![]
        };
        json!({"ok":true,"workspace":alias,"action":"hover","hover":true,
            "definitions":native.as_ref().and_then(|n|n["definitions"].as_array()).map_or(0,Vec::len),
            "intelligence":evidence(source,support,false,status,None)})
    } else {
        let support = provider.as_deref().into_iter().collect();
        if native.is_some() {
            json!({"ok":true,"workspace":alias,"action":"hover","fallbackResultKind":"symbol",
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
