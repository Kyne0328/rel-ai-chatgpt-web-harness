//! Existing compact MCP operation page on the already selected ordinary Work
//! attachment only. Cursors are lexical boundaries, never IDs or authority.
use super::{Fault, Result};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};

pub(super) const FIELDS: &[&str] = &["operationLimit", "operationCursor", "includeResult"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorkChannel {
    LocalStdio,
    LoopbackConnector,
}

#[derive(Debug, PartialEq, Eq)]
struct Boundary(String, String);

fn decode_boundary(input: &str) -> Result<Option<Boundary>> {
    if input.is_empty() {
        return Ok(None); // The release treats "" as page reset.
    }
    if input.len() > 1024 {
        return Err(Fault::InvalidInput);
    }
    // Stock emits unpadded base64url over a JSON tuple, never arbitrary base64
    // or an operation body. Both fields are opaque sort keys, not authority.
    let bytes = URL_SAFE_NO_PAD
        .decode(input)
        .map_err(|_| Fault::InvalidOperationCursor)?;
    let (clock, operation): (String, String) =
        serde_json::from_slice(&bytes).map_err(|_| Fault::InvalidOperationCursor)?;
    Ok(Some(Boundary(clock, operation)))
}

pub(super) fn explicitly_requested(args: &Value) -> Result<bool> {
    if !FIELDS.iter().any(|key| args.get(key).is_some()) {
        return Ok(false);
    }
    if args.get("operationLimit").is_some_and(|v| {
        !v.as_f64()
            .is_some_and(|n| n.fract() == 0.0 && (1.0..=50.0).contains(&n))
    }) || args.get("includeResult").is_some_and(|v| v != false)
    {
        // This role has no result body or operation selector.
        return Err(Fault::InvalidInput);
    }
    if let Some(input) = args.get("operationCursor") {
        let _boundary = decode_boundary(input.as_str().ok_or(Fault::InvalidInput)?)?;
    }
    Ok(true)
}

pub(super) fn archive_absent(row: &Value) -> bool {
    row["backgroundOperation"].is_null()
        && (row["backgroundOperations"].is_null()
            || row["backgroundOperations"]
                .as_array()
                .is_some_and(Vec::is_empty))
}

pub(super) fn project_empty(reply: &mut Value, channel: WorkChannel) {
    // Local stdio retains an explicit empty page. The released connector
    // prunes these empty/null members but retains the explicit false marker.
    if channel == WorkChannel::LocalStdio {
        reply["backgroundOperations"] = json!([]);
        reply["operationCursor"] = Value::Null;
    }
    reply["operationsHasMore"] = json!(false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_request_parses_the_canonical_release_boundary_only() {
        let encode = |value: Value| URL_SAFE_NO_PAD.encode(value.to_string());
        let clock = "2026-12-05T04:52:45.955Z";
        let id = "fallback_4a85f6ab-67d4-403e-a588-03c03b49ae99";
        let input = encode(json!([clock, id]));
        assert_eq!(
            decode_boundary(&input),
            Ok(Some(Boundary(clock.into(), id.into())))
        );
        assert_eq!(decode_boundary(""), Ok(None));
        for invalid in [
            "not-json".to_string(),
            encode(json!({"clock":clock,"operation":id})),
            encode(json!([clock])),
            encode(json!([clock, id, id])),
            encode(json!([1, id])),
            input + "=",
        ] {
            assert_eq!(
                decode_boundary(&invalid),
                Err(Fault::InvalidOperationCursor)
            );
        }
        assert_eq!(decode_boundary(&"x".repeat(1025)), Err(Fault::InvalidInput));
        assert_eq!(explicitly_requested(&json!({})), Ok(false));
        assert_eq!(
            explicitly_requested(
                &json!({"operationLimit":50,"operationCursor":"","includeResult":false})
            ),
            Ok(true)
        );
        assert_eq!(
            explicitly_requested(&json!({"includeResult":true})),
            Err(Fault::InvalidInput)
        );
    }

    #[test]
    fn no_page_can_claim_absence_of_an_unknown_or_existing_archive() {
        assert!(archive_absent(&json!({})));
        assert!(archive_absent(
            &json!({"backgroundOperation":null,"backgroundOperations":[]})
        ));
        for candidate in [
            json!({"backgroundOperation":{}}),
            json!({"backgroundOperations":[{}]}),
            json!({"backgroundOperations":false}),
        ] {
            assert!(!archive_absent(&candidate));
        }
        let mut stdio = json!({"task":{"status":"planning"}});
        let mut connector = stdio.clone();
        project_empty(&mut stdio, WorkChannel::LocalStdio);
        project_empty(&mut connector, WorkChannel::LoopbackConnector);
        assert_eq!(
            stdio,
            json!({"task":{"status":"planning"},"operationsHasMore":false,
            "backgroundOperations":[],"operationCursor":null})
        );
        assert_eq!(
            connector,
            json!({"task":{"status":"planning"},"operationsHasMore":false})
        );
    }
}
