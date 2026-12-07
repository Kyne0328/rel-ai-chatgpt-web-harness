//! Canonical MCP wire adapter for existing explicitly scoped Work attachments.
use crate::{error, frames, owner, protocol, server_metadata, validate_stdio};
use relai_work::session::{self, LoopbackWork, OwnedWorkCopy, StdioWork, WorkFault};
use serde_json::{Value, json};
use std::{io, path::Path};

pub type WorkSelection<'a> = (Option<(&'a Path, &'a Path)>, &'a [std::ffi::OsString]);

pub fn take_work_flags(args: &[std::ffi::OsString]) -> Result<WorkSelection<'_>, &'static str> {
    if !args
        .first()
        .is_some_and(|a| a == "--work-source" || a == "--work-copy")
    {
        return Ok((None, args));
    }
    let [source_flag, source, copy_flag, copy, rest @ ..] = args else {
        return Err("Supply both Work source and fresh copy paths.");
    };
    if source_flag != "--work-source"
        || copy_flag != "--work-copy"
        || !Path::new(source).is_absolute()
        || !Path::new(copy).is_absolute()
    {
        return Err("Work paths must be explicit and absolute.");
    }
    Ok((Some((Path::new(source), Path::new(copy))), rest))
}

/// Start the existing projectless Work-only stdio attachment. The two paths
/// are operator arguments, never derived from MCP requests or a live profile.
pub fn serve_stdio(
    config: &Path,
    source: &Path,
    fresh_copy: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let (_, grant) = owner::load_config_and_read_grant(config)?;
    if grant.is_some() {
        return Err("Work-only stdio cannot use a file read grant.".into());
    }
    let copy =
        OwnedWorkCopy::create_from_closed(source, fresh_copy).map_err(|fault| fault.code())?;
    let mut connection = StdioWork::attach(&copy).map_err(|fault| fault.code())?;
    frames::serve_json(
        &mut io::stdin().lock(),
        &mut io::stdout().lock(),
        false,
        |message| dispatch_stdio(message, &mut connection),
    )
}

/// Dispatch the already-admitted independent HTTP Work attachment. The host
/// still controls listener, headers, concurrency and primary admission;
/// the typed session repeats the Work bearer check on tool calls.
pub fn dispatch_loopback(message: &Value, id: &Value, work: &LoopbackWork, bearer: &str) -> Value {
    dispatch_work(message, id, |args, hint| work.call_wire(bearer, args, hint))
}

/// Dispatch only an owner-selected local Work attachment, not ordinary MCP.
fn dispatch_stdio(message: &Value, work: &mut StdioWork) -> Option<Value> {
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
    invoke: impl FnOnce(&Value, Option<&str>) -> Result<Value, WorkFault>,
) -> Value {
    let mut result = match message["method"].as_str().unwrap_or_default() {
        "server/discover" => json!({"supportedVersions":[protocol::VERSION],
            "capabilities":{"tools":{"listChanged":false}},
            "instructions":"Use manually authorized projectless Work tracking. This attachment cannot access files, operate processes, or activate Goals."}),
        "tools/list" => json!({"tools":[session::tool()]}),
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
    if message["method"] == "tools/call" {
        relai_work::domain::add_wire_status_budget(&message["params"]["arguments"], &mut result);
    }
    json!({"jsonrpc":"2.0","id":id,"result":result})
}
