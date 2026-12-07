//! Canonical MCP wire adapter for existing explicitly scoped Work attachments.
use crate::session::LoopbackWork;
use relai_mcp::{error, protocol, server_metadata, validate_stdio};
use serde_json::{Value, json};

/// Dispatch the already-admitted independent HTTP Work attachment. The host
/// still controls listener, headers, concurrency and primary admission;
/// the typed session repeats the Work bearer check on tool calls.
pub fn dispatch_loopback(message: &Value, id: &Value, work: &LoopbackWork, bearer: &str) -> Value {
    dispatch_work(message, id, |args, hint| work.call_wire(bearer, args, hint))
}

/// Dispatch only an owner-selected local Work attachment, not ordinary MCP.
pub fn dispatch_stdio(message: &Value, work: &mut crate::session::StdioWork) -> Option<Value> {
    match validate_stdio(message) {
        Ok(Some(id)) => Some(dispatch_work(message, id, |args, hint| {
            work.call_wire(args, hint)
        })),
        Ok(None) => None,
        Err(response) => Some(response),
    }
}

fn dispatch_work(
    message: &Value,
    id: &Value,
    invoke: impl FnOnce(&Value, Option<&str>) -> Result<Value, crate::session::WorkFault>,
) -> Value {
    let mut result = match message["method"].as_str().unwrap_or_default() {
        "server/discover" => json!({"supportedVersions":[protocol::VERSION],
            "capabilities":{"tools":{"listChanged":false}},
            "instructions":"Use manually authorized projectless Work tracking. This attachment cannot access files, operate processes, or activate Goals."}),
        "tools/list" => json!({"tools":[crate::session::tool()]}),
        "tools/call"
            if message["params"]["name"] == "relai_work"
                && message["params"]["arguments"].is_object() =>
        {
            let args = &message["params"]["arguments"];
            // No generic MCP context or authority injection: this single
            // hint is forwarded only on the already admitted Work Begin.
            let hint = (args["action"] == "begin")
                .then(|| message["params"]["_meta"]["openai/session"].as_str())
                .flatten();
            match invoke(args, hint) {
                Ok(payload) => {
                    let success = payload["ok"].as_bool().unwrap_or(false);
                    json!({"content":[{"type":"text","text":if success {"Rel.AI operation succeeded."} else {"Rel.AI operation failed."}}],
                        "structuredContent":payload,"isError":!success})
                }
                Err(fault) => {
                    json!({"content":[{"type":"text","text":"Rel.AI Work operation failed."}],
                    "structuredContent":{"ok":false,"errorCode":fault.code()},"isError":true})
                }
            }
        }
        "tools/call" => return error(id, -32602, "Only authorized relai_work is available.", None),
        _ => return error(id, -32601, "Method not found", None),
    };
    result["resultType"] = json!("complete");
    result["ttlMs"] = json!(0);
    result["cacheScope"] = json!("private");
    result["_meta"] = server_metadata(true);
    let args = &message["params"]["arguments"];
    if message["method"] == "tools/call"
        && args["action"] == "status"
        && result["isError"] == false
        && let Ok(Some(max_bytes)) = crate::domain::status_budget_field(args)
    {
        crate::domain::returned_status_budget(&mut result, max_bytes);
    }
    json!({"jsonrpc":"2.0","id":id,"result":result})
}
