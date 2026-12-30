//! Shared MCP envelope admission and response framing. No scope is inferred
//! from request metadata or protocol negotiation.
use crate::protocol::{self, Envelope};
use serde_json::{Value, json};

pub const VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";
pub const INFO_KEY: &str = "io.modelcontextprotocol/clientInfo";
pub const CAPS_KEY: &str = "io.modelcontextprotocol/clientCapabilities";
const SERVER_INFO_KEY: &str = "io.modelcontextprotocol/serverInfo";
pub const MAX_FRAME: u64 = 1024 * 1024;
pub const RELEASE_APPLICATION_VERSION: &str = env!("RELAI_MANIFEST_APPLICATION_VERSION");

// Canonical public connector identity with the repository release version.
// Do not claim the full stock toolSurfaceVersion until its contracts match.
pub fn server_metadata(release: bool) -> Value {
    if release {
        json!({
            SERVER_INFO_KEY: {
                "name": "rel-ai-mcp",
                "version": RELEASE_APPLICATION_VERSION,
                "websiteUrl": "https://kyne0328.github.io/rel-ai-chatgpt-web-harness/",
            },
        })
    } else {
        json!({
            SERVER_INFO_KEY: {
                "name": "rel-ai-mcp-rust-preview",
                "version": env!("CARGO_PKG_VERSION"),
            },
        })
    }
}

pub fn error(id: &Value, code: i32, message: &str, data: Option<Value>) -> Value {
    let mut body = json!({"code":code,"message":message});
    if let Some(data) = data {
        body["data"] = data;
    }
    json!({"jsonrpc":"2.0","id":id,"error":body})
}

// Tagged discovery's static revision information, not its wider tool,
// event, resource, deployment, or task claims.
pub fn released_stdio_discovery_revision(no_file_grant: bool) -> Value {
    let mut revision = json!({
        "targetProtocolVersion": protocol::VERSION,
        "supportedProtocolVersions": [protocol::VERSION],
        "compatibilityMode": "modern",
    });
    // The metadata-only connection accepts each stamped resource request
    // independently. Do not make this claim for a file-granted process or
    // copy the tagged task, tool, session or event metadata.
    if no_file_grant {
        revision["statelessRequestModel"] = json!(true);
    }
    revision
}

pub fn validate_stdio(message: &Value) -> Result<Option<&Value>, Value> {
    let id = match protocol::validate_request(message) {
        Ok(Envelope::Request(id)) => id,
        Ok(Envelope::Notification) => return Ok(None),
        Err(cause) => return Err(error(&Value::Null, cause.code, cause.message, None)),
    };
    let meta = &message["params"]["_meta"];
    let has_envelope = [VERSION_KEY, CAPS_KEY, INFO_KEY]
        .iter()
        .any(|key| meta.get(*key).is_some());
    if has_envelope {
        for key in [CAPS_KEY, INFO_KEY] {
            let problem = match meta.get(key) {
                None => "missing",
                Some(v) if !v.is_object() => "invalid",
                _ => continue,
            };
            return Err(error(
                id,
                -32602,
                &format!(
                    "Invalid _meta envelope for protocol revision {}: {key}: {problem}",
                    protocol::VERSION
                ),
                Some(json!({"envelope":{"key":key,"problem":problem}})),
            ));
        }
    }
    if meta[VERSION_KEY].as_str() != Some(protocol::VERSION) {
        let named = meta[VERSION_KEY]
            .as_str()
            .unwrap_or("the request did not name a protocol version");
        return Err(error(
            id,
            -32022,
            &format!("Unsupported protocol version: {named}"),
            Some(json!({"supported":[protocol::VERSION]})),
        ));
    }
    for key in ["name", "version"] {
        if meta[INFO_KEY][key]
            .as_str()
            .is_none_or(|s| s.trim().is_empty())
        {
            return Err(error(
                id,
                -32602,
                "Invalid client identity in _meta envelope",
                None,
            ));
        }
    }
    Ok(Some(id))
}

/// House private wire metadata in one owner for the standalone and embedded service.
pub fn complete(id: &Value, mut value: Value, release: bool) -> Value {
    value["resultType"] = json!("complete");
    value["ttlMs"] = json!(0);
    value["cacheScope"] = json!("private");
    value["_meta"] = server_metadata(release);
    json!({"jsonrpc":"2.0","id":id,"result":value})
}
