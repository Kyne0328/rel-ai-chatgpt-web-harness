use serde_json::{Value, json};

pub const VERSION: &str = "2026-07-28";
pub const LEGACY_VERSIONS: &[&str] = &["2025-11-25"];

#[derive(Clone, Debug, PartialEq)]
pub enum Envelope<'a> {
    Request(&'a Value),
    Notification,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnvelopeError {
    pub code: i32,
    pub message: &'static str,
}

fn invalid(code: i32, message: &'static str) -> EnvelopeError {
    EnvelopeError { code, message }
}

pub fn validate_request(message: &Value) -> Result<Envelope<'_>, EnvelopeError> {
    let object = message.as_object().ok_or_else(|| {
        invalid(
            -32600,
            "One JSON-RPC request object is required; batches are not supported.",
        )
    })?;
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(invalid(-32600, "A valid JSON-RPC 2.0 request is required."));
    }
    if object
        .get("method")
        .and_then(Value::as_str)
        .is_none_or(|method| relai_config_domain::config::trim(method).is_empty())
    {
        return Err(invalid(
            -32600,
            "JSON-RPC method must be a non-empty string.",
        ));
    }
    let id = object.get("id");
    if id.is_some_and(|id| !id.is_string() && !id.as_f64().is_some_and(f64::is_finite)) {
        return Err(invalid(
            -32600,
            "JSON-RPC id must be a string or finite number when present.",
        ));
    }
    if object
        .get("params")
        .is_some_and(|params| !params.is_object())
    {
        return Err(invalid(
            -32602,
            "JSON-RPC params must be an object when present.",
        ));
    }
    Ok(match id {
        Some(id) => Envelope::Request(id),
        None => Envelope::Notification,
    })
}

pub fn verdict(message: &Value) -> Value {
    match validate_request(message) {
        Ok(Envelope::Request(id)) => json!({"ok": true, "notification": false, "id": id}),
        Ok(Envelope::Notification) => json!({"ok": true, "notification": true}),
        Err(error) => json!({"ok": false, "code": error.code, "error": error.message, "id": null}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_omission_is_distinct_from_explicit_null() {
        assert!(matches!(
            validate_request(&json!({"jsonrpc":"2.0","method":"ping"})),
            Ok(Envelope::Notification)
        ));
        assert_eq!(
            validate_request(&json!({"jsonrpc":"2.0","method":"ping","id":null}))
                .unwrap_err()
                .code,
            -32600
        );
    }
}
