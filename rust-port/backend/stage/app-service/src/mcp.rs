//! Staged application-only families and adapters. The canonical MCP crate
//! owns ordinary local stdio framing, workspace metadata and Read dispatch.
use crate::{protocol, repo_read::ReadGrant};
use relai_mcp::{released_stdio_discovery_revision, server_metadata, workspaces};
pub(crate) use relai_mcp::validate_stdio;
pub use relai_mcp::{MAX_FRAME, VERSION_KEY, INFO_KEY, CAPS_KEY, error};
use serde_json::{Value, json};

#[cfg(target_os = "linux")]
pub struct StdioFileResources<'a> {
    read: relai_mcp::ReadConnection<'a>,
    application_grant: Option<&'a ReadGrant>,
}

#[cfg(target_os = "linux")]
impl<'a> StdioFileResources<'a> {
    pub fn new(grant: Option<&'a ReadGrant>) -> Self {
        Self { read: relai_mcp::ReadConnection::new(grant.map(ReadGrant::canonical)), application_grant: grant }
    }
    pub fn dispatch(&mut self, message: &Value, cfg: &Value) -> Option<Value> {
        let grant = self.application_grant;
        self.read.dispatch_with(message, cfg, |id| dispatch_with_mode(message, cfg, id, grant, true, false))
    }
}

#[cfg(target_os = "linux")]
pub const RELEASE_FILE_TOOL_NAMES: &[&str] = &[
    crate::released_read::NAME,
    relai_mcp::snapshot::NAME,
    crate::released_search::NAME,
];

#[cfg(all(
    target_os = "linux",
    any(feature = "inspect-preview", feature = "released-rust-symbol")
))]
pub(crate) const RELEASE_SYMBOL_TOOL_NAMES: &[&str] = &[
    crate::released_read::NAME,
    relai_mcp::snapshot::NAME,
    crate::released_search::NAME,
    crate::released_symbol::NAME,
];

pub fn dispatch_stdio(message: &Value, cfg: &Value, grant: Option<&ReadGrant>) -> Option<Value> {
    dispatch_stdio_mode(message, cfg, grant, false)
}

fn dispatch_stdio_mode(
    message: &Value,
    cfg: &Value,
    grant: Option<&ReadGrant>,
    release: bool,
) -> Option<Value> {
    match validate_stdio(message) {
        Ok(Some(id)) => dispatch_with_mode(message, cfg, id, grant, release, false),
        Ok(None) => None,
        Err(response) => Some(response),
    }
}

#[cfg(target_os = "linux")]
pub fn dispatch_work_stdio(
    message: &Value,
    work: &mut crate::released_work_session::StdioWork,
) -> Option<Value> {
    match validate_stdio(message) {
        Ok(Some(id)) => Some(dispatch_work(message, id, |args, hint| work.call_wire(args, hint))),
        Ok(None) => None,
        Err(response) => Some(response),
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn dispatch_work(
    message: &Value,
    id: &Value,
    invoke: impl FnOnce(&Value, Option<&str>) -> Result<Value, crate::released_work_session::WorkFault>,
) -> Value {
    let mut result = match message["method"].as_str().unwrap_or_default() {
        "server/discover" => json!({"supportedVersions":[protocol::VERSION],
            "capabilities":{"tools":{"listChanged":false}},
            "instructions":"Use manually authorized projectless Work tracking. This attachment cannot access files, operate processes, or activate Goals."}),
        "tools/list" => json!({"tools":[crate::released_work_session::tool()]}),
        "tools/call"
            if message["params"]["name"] == "relai_work"
                && message["params"]["arguments"].is_object() =>
        {
            let args = &message["params"]["arguments"];
            // No generic MCP context or authority injection: this single
            // hint is forwarded only on the already admitted Work Begin.
            let hint = (args["action"] == "begin").then(|| {
                message["params"]["_meta"]["openai/session"].as_str()
            }).flatten();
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
        && let Ok(Some(max_bytes)) = crate::release_work::status_budget_field(args)
    {
        crate::release_work::returned_status_budget(&mut result, max_bytes);
    }
    json!({"jsonrpc":"2.0","id":id,"result":result})
}

pub(crate) fn dispatch_with_grant(
    message: &Value,
    cfg: &Value,
    id: &Value,
    grant: Option<&ReadGrant>,
) -> Option<Value> {
    dispatch_with_mode(message, cfg, id, grant, false, false)
}

#[cfg(target_os = "linux")]
pub(crate) fn dispatch_release_http(
    message: &Value,
    cfg: &Value,
    id: &Value,
    grant: Option<&ReadGrant>,
) -> Option<Value> {
    dispatch_with_mode(message, cfg, id, grant, true, true)
}

// Match the tagged list order of the already-selected ordinary stdio tools.
// Unknown future rows retain their original display order; this is not a catalog.
#[cfg(target_os = "linux")]
fn order_released_stdio_tools(tools: &mut [Value]) {
    let rank = |item: &Value| match item["name"].as_str() {
        Some("relai_snapshot") => Some(0),
        Some("relai_read") => Some(1),
        Some("relai_search") => Some(2),
        Some("relai_inspect") => Some(3),
        _ => None,
    };
    if tools.iter().all(|item| rank(item).is_some()) {
        tools.sort_by_key(rank);
    }
}

// Match only the two human-facing invocation labels for read tools already
// selected for this catalog. Do not copy the reference tool's securitySchemes,
// permissions, or full input/output schema.
#[cfg(target_os = "linux")]
fn add_released_invocation_labels(tools: &mut [Value], connector: bool) {
    for tool in tools {
        let (invoking, invoked) = match tool["name"].as_str() {
            Some("relai_read") => ("Reading repository…", "Repository read"),
            Some("relai_search") => ("Searching repository…", "Repository searched"),
            Some("relai_inspect") if !connector => ("Inspecting code…", "Code inspected"),
            _ => continue,
        };
        tool["_meta"]["openai/toolInvocation/invoking"] = json!(invoking);
        tool["_meta"]["openai/toolInvocation/invoked"] = json!(invoked);
    }
}

fn dispatch_with_mode(
    message: &Value,
    cfg: &Value,
    id: &Value,
    grant: Option<&ReadGrant>,
    release: bool,
    connector: bool,
) -> Option<Value> {
    #[cfg(not(target_os = "linux"))]
    let _ = connector;
    let mut result = match message["method"].as_str().unwrap_or_default() {
        "server/discover" => {
            let mut discovery = json!({
            "supportedVersions":[protocol::VERSION],
            "capabilities":{"resources":{"listChanged":false}},
            "instructions":"Experimental local Rust preview. Read-only workspace metadata only; no tools, credentials, or state writes."
            });
            if grant.is_some() {
                discovery["capabilities"]["tools"] = json!({"listChanged":false});
                discovery["instructions"] = json!(
                    "Local Rust preview. Read-only workspace metadata and explicitly granted fixture files."
                );
            }
            if release {
                discovery["instructions"] = json!(
                    "Rel.AI MCP provides access to explicitly granted workspace files. Only tools listed by this server are available."
                );
                if !connector {
                    discovery["capabilities"]["experimental"] =
                        json!({"relai": released_stdio_discovery_revision(grant.is_none())});
                }
            }
            discovery
        }
        #[cfg(target_os = "linux")]
        "tools/list" if release => {
            let mut tools = grant
                .map(|g| g.released_tools(connector))
                .unwrap_or_default();
            if !connector {
                order_released_stdio_tools(&mut tools);
            }
            add_released_invocation_labels(&mut tools, connector);
            json!({"tools":tools})
        }
        #[cfg(target_os = "linux")]
        "tools/call" if release => {
            let Some(g) = grant else {
                return Some(error(id, -32602, "No file read grant is configured.", None));
            };
            let Some(args) = message["params"]["arguments"].as_object() else {
                return Some(error(id, -32602, "Tool arguments must be an object.", None));
            };
            if !g.has_primary_grants() && (connector || message["params"]["name"] != crate::released_read::NAME) {
                return Some(error(id, -32602, "Unknown tool.", None));
            }
            let answer = match message["params"]["name"].as_str() {
                Some(crate::released_read::NAME) if connector => g.released_read(args, true),
                Some(relai_mcp::snapshot::NAME) if connector => {
                    relai_mcp::snapshot::call(g.canonical(), args, true)
                }
                Some(crate::released_search::NAME)
                    if connector || args.get("action").and_then(Value::as_str)
                        == Some(relai_mcp::search::SYMBOL_EXTENSION_ACTION) =>
                    g.released_search(args, connector),
                #[cfg(feature = "released-rust-references")]
                Some(crate::released_qualified_rust::NAME)
                    if !connector && g.released_qualified_rust_handles(args) =>
                {
                    g.released_qualified_rust(args)
                }
                #[cfg(feature = "released-rust-references")]
                Some(crate::released_grant_review::NAME)
                    if !connector && g.released_grant_review_handles(args) =>
                {
                    g.released_grant_review(args)
                }
                #[cfg(feature = "released-rust-references")]
                Some(crate::released_related_export::NAME)
                    if !connector
                        && g.released_import_impact_available()
                        && args.get("action").and_then(Value::as_str)
                            == Some(crate::released_related_export::ACTION) =>
                {
                    g.released_related_export(args)
                }
                #[cfg(feature = "released-rust-references")]
                Some(crate::released_import_impact::NAME)
                    if !connector
                        && g.released_import_impact_available()
                        && args.get("action").and_then(Value::as_str)
                            == Some(crate::released_import_impact::ACTION) =>
                {
                    g.released_import_impact(args)
                }
                #[cfg(feature = "released-rust-references")]
                Some(crate::released_architecture::NAME)
                    if !connector
                        && g.released_diagnostics_available()
                        && args.get("action").and_then(Value::as_str)
                            == Some(crate::released_architecture::DIAGNOSTICS_ACTION) =>
                {
                    g.released_diagnostics(args)
                }
                #[cfg(feature = "released-rust-references")]
                Some(crate::released_architecture::NAME)
                    if !connector
                        && g.released_architecture_available()
                        && args.get("action").and_then(Value::as_str)
                            == Some(crate::released_architecture::ACTION) =>
                {
                    g.released_architecture(args)
                }
                #[cfg(any(feature = "inspect-preview", feature = "released-rust-symbol"))]
                Some(crate::released_symbol::NAME)
                    if !connector && g.local_typescript_symbol_available() =>
                {
                    g.local_typescript_symbol(args)
                }
                #[cfg(any(feature = "inspect-preview", feature = "released-rust-symbol"))]
                Some(crate::released_symbol::NAME)
                    if g.released_tool_names()
                        .contains(&crate::released_symbol::NAME) =>
                {
                    g.released_inspect(args, connector)
                }

                _ => return Some(error(id, -32602, "Unknown tool.", None)),
            };
            match answer {
                Ok(result) => result,
                Err(problem) => return Some(error(id, -32602, problem, None)),
            }
        }
        "tools/list" if grant.is_some() => grant.expect("grant").list(),
        "tools/call" if grant.is_some() => match grant.expect("grant").call(&message["params"]) {
            Ok(result) => result,
            Err(message) => return Some(error(id, -32602, message, None)),
        },
        "resources/list" => {
            let base = vec![workspaces::resource()];
            #[cfg(target_os = "linux")]
            let base = if release && !connector {
                base.into_iter()
                    .chain(grant.into_iter().flat_map(ReadGrant::workspace_navigation_catalog))
                    .collect()
            } else {
                base
            };
            json!({"resources":base})
        }
        "resources/read" => {
            let Some(uri) = message["params"]["uri"].as_str() else {
                return Some(error(id, -32602, "Resource URI must be a string.", None));
            };
            if uri != workspaces::URI {
                #[cfg(target_os = "linux")]
                if release
                    && !connector
                    && let Some(g) = grant
                    && let Some(kind) = g.workspace_navigation_kind(uri)
                {
                    if !message["params"].as_object().is_some_and(|obj| {
                        obj.keys().all(|k| matches!(k.as_str(), "uri" | "_meta"))
                    }) {
                        return Some(error(id, -32602, kind.unexpected_arguments(), None));
                    }
                    let Some(mut projection) = g.workspace_navigation_resource(uri) else {
                        return Some(error(id, -32602, kind.unavailable(), None));
                    };
                    projection["resultType"] = json!("complete");
                    projection["ttlMs"] = json!(0);
                    projection["cacheScope"] = json!("private");
                    projection["_meta"] = server_metadata(true);
                    return Some(json!({"jsonrpc":"2.0","id":id,"result":projection}));
                }
                if release && !connector && uri.starts_with("relai://workspace/") {
                    return Some(error(id, -32602, "Workspace resource unavailable.", None));
                }
                return Some(error(
                    id,
                    -32602,
                    &format!("Resource not found: {uri}"),
                    Some(json!({"uri":uri})),
                ));
            }
            match workspaces::read(cfg, grant.map(|granted| granted.canonical().alias()), release && !connector) {
                Ok(body) => body,
                Err(problem) => return Some(error(id, -32603, &problem, None)),
            }
        }
        _ => return Some(error(id, -32601, "Method not found", None)),
    };
    result["resultType"] = json!("complete");
    result["ttlMs"] = json!(0);
    result["cacheScope"] = json!("private");
    result["_meta"] = server_metadata(release);
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

#[cfg(test)]
mod identity_tests {
    use super::*;

    #[test]
    fn released_stdio_workspace_display_orders_only_stock_ascii_aliases() {
        let input = [
            "alpha9", "Alpha-Z", ".prefix", "alpha_demo", "ALPHA",
            "alpha-z", "Alpha.z", "alpha", "a2", "a10", "_prefix", "-prefix",
        ];
        let mut rows = input.map(|alias| json!({"alias":alias,"retained":alias}));
        workspaces::sort_release_stdio_workspace_rows(&mut rows);
        let expected = [
            "_prefix", "-prefix", ".prefix", "a10", "a2", "alpha", "ALPHA",
            "alpha_demo", "alpha-z", "Alpha-Z", "Alpha.z", "alpha9",
        ];
        for (row, alias) in rows.iter().zip(expected) {
            assert_eq!(*row, json!({"alias":alias,"retained":alias}));
        }
        let mut unsupported = [
            json!({"alias":"a-b"}), json!({"alias":"a_b"}), json!({"alias":"a b"}),
        ];
        let before = unsupported.clone();
        sort_release_stdio_workspace_rows(&mut unsupported);
        assert_eq!(unsupported, before);
    }

    #[test]
    fn released_ordinary_stdio_discovery_revision_is_metadata_only() {
        assert_eq!(
            released_stdio_discovery_revision(false),
            json!({
                "targetProtocolVersion": protocol::VERSION,
                "supportedProtocolVersions": [protocol::VERSION],
                "compatibilityMode": "modern",
            })
        );
        let discovery = json!({"method":"server/discover","params":{}});
        let id = json!("local-discovery");
        let configs = json!({});
        let dispatch = |release, connector| {
            dispatch_with_mode(&discovery, &configs, &id, None, release, connector).unwrap()
        };
        let mut local = dispatch(true, false);
        let features = local["result"]["capabilities"].as_object_mut().unwrap();
        assert_eq!(
            features.remove("experimental").unwrap(),
            json!({"relai": released_stdio_discovery_revision(true)})
        );
        assert_eq!(local, dispatch(true, true));
        assert!(dispatch(false, false)["result"]["capabilities"].get("experimental").is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn released_ordinary_stdio_tool_order_only_reorders_selected_rows() {
        let read = json!({"name":"relai_read","retained":"read"});
        let snapshot = json!({"name":"relai_snapshot","retained":"snapshot"});
        let search = json!({"name":"relai_search","retained":"search"});
        let inspect = json!({"name":"relai_inspect","retained":"inspect"});
        let mut tools = [read.clone(), snapshot.clone(), search.clone(), inspect.clone()];
        order_released_stdio_tools(&mut tools);
        assert_eq!(tools, [snapshot.clone(), read.clone(), search, inspect]);
        let mut unrelated = [read, json!({"name":"future-kind"}), snapshot];
        let original = unrelated.clone();
        order_released_stdio_tools(&mut unrelated);
        assert_eq!(unrelated, original);
        order_released_stdio_tools(&mut []);
    }

    #[test]
    fn released_metadata_adds_only_the_canonical_website() {
        let release = server_metadata(true);
        let info = release[SERVER_INFO_KEY].as_object().unwrap();
        assert_eq!(info.len(), 3);
        assert_eq!(info["name"], "rel-ai-mcp");
        assert_eq!(info["version"], "1.3.0");
        assert_eq!(
            info["websiteUrl"],
            "https://kyne0328.github.io/rel-ai-chatgpt-web-harness/"
        );
        assert!(!info.contains_key("toolSurfaceVersion"));
        assert_eq!(
            server_metadata(false),
            json!({SERVER_INFO_KEY:{
                "name":"rel-ai-mcp-rust-preview","version":env!("CARGO_PKG_VERSION")
            }})
        );
    }
}
