//! The normal local Read MCP connection. Borrowed startup grants bind the
//! artifact ledger for this connection's lifetime. An embedding host may
//! dispatch only its separate non-Read families after this layer admits wire.
#[cfg(target_os = "linux")]
use crate::workspaces;
use crate::{complete, error, released_stdio_discovery_revision, validate_stdio};
#[cfg(target_os = "linux")]
use relai_read_action::{
    ARTIFACT_PREFIX as PREFIX, ARTIFACT_UNAVAILABLE as FAILURE, StdioReadSession,
};
use relai_read_action::{NAME as READ, ReadGrant};
use serde_json::{Value, json};

fn valid_template_params(params: &Value) -> bool {
    // The released SDK ignores a string cursor for this one-page catalog.
    // No extra selector can switch scope or express a resource URI here.
    valid_params(params, &["cursor"]) && params.get("cursor").is_none_or(Value::is_string)
}

fn valid_params(params: &Value, expected: &[&str]) -> bool {
    params.as_object().is_some_and(|fields| {
        fields
            .keys()
            .all(|k| k == "_meta" || expected.contains(&k.as_str()))
    })
}

/// The released modern stdio channel stops treating a missing envelope as
/// an opening protocol-negotiation error after a valid non-discovery request.
/// This stronger refusal does not authorize the request, nor any future one.
fn admitted_missing_envelope(message: &Value, admitted: bool) -> Option<Value> {
    use crate::protocol::{VERSION, validate_request};
    use crate::{CAPS_KEY, INFO_KEY, VERSION_KEY};
    if !admitted
        || !matches!(
            message["method"].as_str(),
            Some(
                "server/discover"
                    | "tools/list"
                    | "tools/call"
                    | "resources/list"
                    | "resources/read"
            )
        )
    {
        return None;
    }
    let crate::protocol::Envelope::Request(id) = validate_request(message).ok()? else {
        return None;
    };
    if let Some(meta) = message["params"].get("_meta") {
        let fields = meta.as_object()?;
        if [VERSION_KEY, CAPS_KEY, INFO_KEY]
            .iter()
            .any(|key| fields.contains_key(*key))
        {
            // Partial, invalid, or unsupported-version claims retain the
            // current fail-closed detailed validator; never pick an era here.
            return None;
        }
    }
    let reason = format!(
        "Request is missing the required _meta envelope for protocol revision {VERSION} ({VERSION_KEY}, {CAPS_KEY})"
    );
    Some(error(id, -32602, &reason, None))
}

// The tagged modern stdio dispatcher rejects these unsupported metadata methods
// before reading per-call metadata on an already negotiated channel. Only
// change the denial reply; never forward an unvalidated request to a handler.
fn admitted_unsupported_metadata_method(message: &Value, admitted: bool) -> Option<Value> {
    if !admitted || !matches!(message["method"].as_str(), Some("ping" | "prompts/list")) {
        return None;
    }
    if message["params"]
        .get("_meta")
        .is_some_and(|meta| !meta.is_object())
    {
        return None;
    }
    let crate::protocol::Envelope::Request(id) = crate::protocol::validate_request(message).ok()?
    else {
        return None;
    };
    Some(error(id, -32601, "Method not found", None))
}

// Mirror the stock opening diagnosis, not its negotiation behavior. Only an
// already-refused ordinary discovery with a small date-shaped token gains
// the typed field. This function cannot admit a request or alter the channel.
fn annotate_refused_opening_discovery_version(
    message: &Value,
    admitted: bool,
    response: &mut Value,
) {
    use crate::{INFO_KEY, VERSION_KEY};
    if admitted || message["method"] != "server/discover" || response["error"]["code"] != -32022 {
        return;
    }
    let meta = &message["params"]["_meta"];
    let Some(requested) = meta[VERSION_KEY].as_str() else {
        return;
    };
    let [a, b, c, d, b'-', e, f, b'-', g, h] = requested.as_bytes() else {
        return;
    };
    if ![a, b, c, d, e, f, g, h].into_iter().all(u8::is_ascii_digit)
        || ["name", "version"].iter().any(|key| {
            meta[INFO_KEY][*key]
                .as_str()
                .is_none_or(|name| name.trim().is_empty())
        })
    {
        return;
    }
    if let Some(data) = response
        .get_mut("error")
        .and_then(|e| e.get_mut("data"))
        .and_then(Value::as_object_mut)
    {
        data.entry("requested")
            .or_insert_with(|| Value::String(requested.into()));
    }
}

/// Kept by the normal stdio loop. The grant never changes and no ledger state
/// belongs to the shared read grant, HTTP connector, or request client metadata.
pub struct ReadConnection<'a> {
    grant: Option<&'a ReadGrant>,
    #[cfg(target_os = "linux")]
    reads: Option<StdioReadSession<'a>>,
    modern_admitted: bool,
    serial: relai_serial::Sessions,
    ssh: crate::ssh_mcp::Sessions,
}

impl<'a> ReadConnection<'a> {
    pub fn new(grant: Option<&'a ReadGrant>) -> Self {
        Self {
            grant,
            #[cfg(target_os = "linux")]
            reads: grant.map(StdioReadSession::new),
            modern_admitted: false,
            serial: relai_serial::Sessions::new(),
            ssh: crate::ssh_mcp::Sessions::default(),
        }
    }

    pub fn dispatch(&mut self, message: &Value, cfg: &Value) -> Option<Value> {
        self.dispatch_with(message, cfg, |_| None)
    }

    /// Non-Read extension dispatch stays behind this transport's unchanged
    /// envelope checks. A callback supplies no authority to the Read runtime.
    pub fn dispatch_with(
        &mut self,
        message: &Value,
        cfg: &Value,
        host: impl FnOnce(&Value) -> Option<Value>,
    ) -> Option<Value> {
        self.dispatch_routes(
            message,
            cfg,
            #[cfg(target_os = "linux")]
            None,
            host,
        )
    }

    /// The usual transport may lend its live profile Work authority for Read
    /// after authentication and current configured Workspace authorization.
    /// Read is owned by that route, including any refusal; there is no
    /// fallback to the finite-grant branch or to the legacy host.
    #[cfg(target_os = "linux")]
    pub fn dispatch_live_read(
        &mut self,
        message: &Value,
        cfg: &Value,
        live: &mut crate::live_read::LiveRead<'_>,
        host: impl FnOnce(&Value) -> Option<Value>,
    ) -> Option<Value> {
        self.dispatch_routes(message, cfg, Some(live), host)
    }

    fn dispatch_routes(
        &mut self,
        message: &Value,
        cfg: &Value,
        #[cfg(target_os = "linux")] mut live_route: Option<&mut crate::live_read::LiveRead<'_>>,
        host: impl FnOnce(&Value) -> Option<Value>,
    ) -> Option<Value> {
        let id = match validate_stdio(message) {
            Ok(Some(id)) => id,
            Ok(None) => return None,
            Err(mut response) => {
                return admitted_unsupported_metadata_method(message, self.modern_admitted)
                    .or_else(|| admitted_missing_envelope(message, self.modern_admitted))
                    .or_else(|| {
                        annotate_refused_opening_discovery_version(
                            message,
                            self.modern_admitted,
                            &mut response,
                        );
                        Some(response)
                    });
            }
        };
        if message["method"] != "server/discover" {
            self.modern_admitted = true;
        }
        let params = &message["params"];
        if message["method"] == "tools/call" && params["name"] == crate::serial_mcp::NAME {
            if !valid_params(params, &["name", "arguments"]) {
                return Some(error(id, -32602, "Invalid Serial parameters.", None));
            }
            let Some(args) = params["arguments"].as_object() else {
                return Some(error(id, -32602, "Tool arguments must be an object.", None));
            };
            return Some(match crate::serial_mcp::call(&mut self.serial, cfg, args) {
                Ok(value) => complete(id, value, true),
                Err(code) => error(id, -32602, code, None),
            });
        }
        if message["method"] == "tools/call" && params["name"] == crate::ssh_mcp::NAME {
            if !valid_params(params, &["name", "arguments"]) {
                return Some(error(id, -32602, "Invalid SSH parameters.", None));
            }
            let Some(args) = params["arguments"].as_object() else {
                return Some(error(id, -32602, "Tool arguments must be an object.", None));
            };
            return Some(match crate::ssh_mcp::call(&mut self.ssh, cfg, args) {
                Ok(value) => complete(id, value, true),
                Err(code) => error(id, -32602, code, None),
            });
        }
        #[cfg(target_os = "linux")]
        if let Some(live) = live_route.as_deref_mut()
            && message["method"] == "tools/call"
            && params["name"] == READ
        {
            let body = if !valid_params(params, &["name", "arguments"]) {
                Err("Invalid Read parameters.")
            } else {
                params["arguments"]
                    .as_object()
                    .ok_or("Tool arguments must be an object.")
                    .and_then(|args| live.call(args, cfg))
            };
            return Some(match body {
                Ok(body) => complete(id, body, true),
                Err(reason) => error(id, -32602, reason, None),
            });
        }
        #[cfg(target_os = "linux")]
        if let Some(live) = live_route
            && message["method"] == "resources/read"
            && params
                .get("uri")
                .and_then(Value::as_str)
                .is_some_and(|uri| uri.starts_with(crate::live_read::ARTIFACT_PREFIX))
        {
            let body = if valid_params(params, &["uri"]) {
                live.read_resource(params["uri"].as_str().expect("checked URI"), cfg, None)
            } else {
                Err("Invalid resource parameters.")
            };
            return Some(match body {
                Ok(body) => complete(id, body, true),
                Err(reason) => error(id, -32602, reason, None),
            });
        }
        let result: Option<Value> = match message["method"].as_str() {
            #[cfg(any(target_os = "macos", windows))]
            Some("tools/call") if params["name"] == READ => {
                let unavailable = "No exact file read grant is available.";
                if !valid_params(params, &["name", "arguments"]) {
                    return Some(error(id, -32602, unavailable, None));
                }
                let Some(grant) = self.grant else {
                    return Some(error(id, -32602, unavailable, None));
                };
                let Some(args) = params["arguments"].as_object() else {
                    return Some(error(id, -32602, "Tool arguments must be an object.", None));
                };
                #[cfg(windows)]
                let body = grant.call_windows_stdio(args);
                #[cfg(target_os = "macos")]
                let body = grant.call_macos_stdio(args);
                return Some(match body {
                    Ok(body) => complete(id, body, true),
                    Err(problem) => error(id, -32602, problem, None),
                });
            }
            #[cfg(target_os = "linux")]
            Some("tools/call") if params["name"] == READ => {
                let args = params["arguments"].as_object();
                let skill = args.is_some_and(|args| args.contains_key("skill"));
                let file_link = params["arguments"]["asResource"] == true;
                let unavailable = if skill {
                    "Project skill unavailable."
                } else if file_link {
                    FAILURE
                } else {
                    "No file read grant is configured."
                };
                if (skill || file_link) && !valid_params(params, &["name", "arguments"]) {
                    return Some(error(id, -32602, unavailable, None));
                }
                let Some(reads) = self.reads.as_mut() else {
                    return Some(error(id, -32602, unavailable, None));
                };
                let Some(args) = args else {
                    return Some(error(id, -32602, "Tool arguments must be an object.", None));
                };
                match reads.call(args) {
                    Ok(value) => Some(value),
                    Err(problem) => return Some(error(id, -32602, problem, None)),
                }
            }
            #[cfg(any(target_os = "linux", target_os = "macos", windows))]
            Some("tools/call") if params["name"] == relai_snapshot::action::NAME => {
                #[cfg(any(target_os = "macos", windows))]
                if !valid_params(params, &["name", "arguments"]) {
                    return Some(error(id, -32602, "Invalid Snapshot parameters.", None));
                }
                let Some(grant) = self.grant else {
                    return Some(error(id, -32602, "No file read grant is configured.", None));
                };
                let Some(args) = params["arguments"].as_object() else {
                    return Some(error(id, -32602, "Tool arguments must be an object.", None));
                };
                if grant.paths().is_empty() {
                    return Some(error(id, -32602, "Unknown tool.", None));
                }
                match relai_snapshot::action::call(grant, cfg, args, false) {
                    Ok(value) => Some(value),
                    Err(problem) => return Some(error(id, -32602, problem, None)),
                }
            }
            #[cfg(target_os = "linux")]
            Some("tools/call") if params["name"] == crate::search::NAME => {
                let Some(grant) = self.grant else {
                    return Some(error(id, -32602, "No file read grant is configured.", None));
                };
                let Some(args) = params["arguments"].as_object() else {
                    return Some(error(id, -32602, "Tool arguments must be an object.", None));
                };
                if grant.paths().is_empty() {
                    return Some(error(id, -32602, "Unknown tool.", None));
                }
                if args.get("action").and_then(Value::as_str)
                    == Some(crate::search::SYMBOL_EXTENSION_ACTION)
                {
                    return Some(
                        host(id).unwrap_or_else(|| error(id, -32602, crate::search::REFUSED, None)),
                    );
                }
                match crate::search::call(grant, args, false) {
                    Ok(value) => Some(value),
                    Err(problem) => return Some(error(id, -32602, problem, None)),
                }
            }
            #[cfg(target_os = "linux")]
            Some("resources/read")
                if params["uri"]
                    .as_str()
                    .is_some_and(|uri| uri.starts_with(PREFIX)) =>
            {
                let Some(reads) = self
                    .reads
                    .as_mut()
                    .filter(|_| valid_params(params, &["uri"]))
                else {
                    return Some(error(id, -32602, FAILURE, None));
                };
                match reads.redeem(params["uri"].as_str()?) {
                    Ok(value) => Some(value),
                    Err(problem) => return Some(error(id, -32602, problem, None)),
                }
            }
            #[cfg(target_os = "linux")]
            Some("resources/templates/list")
                if self
                    .reads
                    .as_ref()
                    .is_some_and(StdioReadSession::has_artifacts) =>
            {
                if !valid_template_params(params) {
                    return Some(error(
                        id,
                        -32602,
                        "Invalid resource template parameters.",
                        None,
                    ));
                }
                self.reads.as_ref().map(StdioReadSession::templates)
            }
            // Ordinary clients independently enumerate fixed resources and
            // templates. No eligible artifact grant means a successfully empty
            // page, not an unsupported protocol method. No flags, files, or
            // ledger entries are inspected by this branch.
            Some("resources/templates/list") if valid_template_params(params) => {
                Some(json!({"resourceTemplates":[]}))
            }
            #[cfg(target_os = "linux")]
            Some("tools/list") => {
                let mut previous = host(id).unwrap_or_else(|| self.base(message, cfg, id));
                if let Some(reads) = self.reads.as_ref()
                    && let Some(tool) = previous["result"]["tools"]
                        .as_array_mut()
                        .and_then(|rows| rows.iter_mut().find(|t| t["name"] == READ))
                {
                    reads.decorate_file_tool(tool);
                }
                if crate::serial_mcp::enabled(cfg) {
                    if let Some(tools) = previous["result"]["tools"].as_array_mut()
                        && !tools
                            .iter()
                            .any(|tool| tool["name"] == crate::serial_mcp::NAME)
                    {
                        tools.push(crate::serial_mcp::tool());
                    }
                }
                if crate::ssh_mcp::enabled(cfg) {
                    if let Some(tools) = previous["result"]["tools"].as_array_mut()
                        && !tools
                            .iter()
                            .any(|tool| tool["name"] == crate::ssh_mcp::NAME)
                    {
                        tools.push(crate::ssh_mcp::tool());
                    }
                }
                return Some(previous);
            }
            _ => return Some(host(id).unwrap_or_else(|| self.base(message, cfg, id))),
        };
        Some(match result {
            Some(value) => complete(id, value, true),
            #[cfg(target_os = "linux")]
            None => error(id, -32602, FAILURE, None),
            #[cfg(any(target_os = "macos", windows))]
            None => error(id, -32602, "Resource not found.", None),
        })
    }
    fn base(&self, message: &Value, cfg: &Value, id: &Value) -> Value {
        let body = match message["method"].as_str() {
            Some("server/discover") => {
                let mut capabilities = json!({"resources":{"listChanged":false},
                    "experimental":{"relai":released_stdio_discovery_revision(self.grant.is_none())}});
                #[cfg(any(target_os = "macos", windows))]
                capabilities
                    .as_object_mut()
                    .expect("capabilities object")
                    .remove("resources");
                if self.grant.is_some()
                    || crate::serial_mcp::enabled(cfg)
                    || crate::ssh_mcp::enabled(cfg)
                {
                    capabilities["tools"] = json!({"listChanged":false});
                }
                json!({"supportedVersions":[crate::protocol::VERSION],"capabilities":capabilities,
                    "instructions":"Rel.AI MCP provides access to explicitly granted workspace files. Only tools listed by this server are available."})
            }
            Some("tools/list") => {
                let mut rows = self
                    .grant
                    .map(|grant| {
                        #[cfg(target_os = "linux")]
                        let mut tool = grant.file_tool(false);
                        #[cfg(windows)]
                        let mut tool = grant.windows_stdio_tool();
                        #[cfg(target_os = "macos")]
                        let mut tool = grant.macos_stdio_tool();
                        tool["_meta"]["openai/toolInvocation/invoking"] =
                            json!("Reading repository…");
                        tool["_meta"]["openai/toolInvocation/invoked"] = json!("Repository read");
                        let mut rows = Vec::with_capacity(2);
                        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
                        rows.extend(relai_snapshot::action::tool(grant, false));
                        rows.push(tool);
                        #[cfg(target_os = "linux")]
                        if !grant.paths().is_empty() {
                            let mut search = crate::search::tool(grant, false);
                            search["_meta"]["openai/toolInvocation/invoking"] =
                                json!("Searching repository…");
                            search["_meta"]["openai/toolInvocation/invoked"] =
                                json!("Repository searched");
                            rows.push(search);
                        }
                        rows
                    })
                    .unwrap_or_default();
                if crate::serial_mcp::enabled(cfg) {
                    rows.push(crate::serial_mcp::tool());
                }
                if crate::ssh_mcp::enabled(cfg) {
                    rows.push(crate::ssh_mcp::tool());
                }
                json!({"tools":rows})
            }
            #[cfg(any(target_os = "macos", windows))]
            Some("resources/list") => json!({"resources":[]}),
            #[cfg(any(target_os = "macos", windows))]
            Some("resources/read") => return error(id, -32602, "Resource not found.", None),
            #[cfg(target_os = "linux")]
            Some("resources/list") => json!({"resources":[workspaces::resource()]}),
            #[cfg(target_os = "linux")]
            Some("resources/read") => {
                let Some(uri) = message["params"]["uri"].as_str() else {
                    return error(id, -32602, "Resource URI must be a string.", None);
                };
                if uri != workspaces::URI {
                    return error(id, -32602, "Resource not found.", None);
                }
                match workspaces::read(cfg, self.grant.map(ReadGrant::alias), true) {
                    Ok(body) => body,
                    Err(problem) => return error(id, -32603, &problem, None),
                }
            }
            Some("tools/call") => return error(id, -32602, "Unknown tool.", None),
            _ => return error(id, -32601, "Method not found", None),
        };
        complete(id, body, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projectless_devices_pass_real_stdio_envelope_without_repository_or_device_grants() {
        let mut connection = ReadConnection::new(None);
        let cfg = json!({"workspaces":{},"deviceAccess":{
            "serial":{"enabled":true,"allowWrite":false,"approvedPorts":[]},
            "ssh":{"enabled":true,"allowInput":false,"approvedHosts":[]}
        }});
        let meta = json!({
            crate::VERSION_KEY:crate::protocol::VERSION,
            crate::INFO_KEY:{"name":"test-device-client","version":"1"},
            crate::CAPS_KEY:{}
        });
        let frame = |id, method: &str, params: Value| {
            json!({
                "jsonrpc":"2.0", "id":id, "method":method, "params":params
            })
        };
        let listed = connection
            .dispatch(&frame(1, "tools/list", json!({"_meta":meta.clone()})), &cfg)
            .unwrap();
        let names = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, vec![crate::serial_mcp::NAME, crate::ssh_mcp::NAME]);

        for (name, args) in [
            (
                crate::serial_mcp::NAME,
                json!({"action":"open","port":"COM3"}),
            ),
            (
                crate::ssh_mcp::NAME,
                json!({"action":"open","host":"router.local","user":"admin"}),
            ),
        ] {
            let reply = connection
                .dispatch(
                    &frame(
                        2,
                        "tools/call",
                        json!({"_meta":meta.clone(),"name":name,"arguments":args}),
                    ),
                    &cfg,
                )
                .unwrap();
            assert_eq!(reply["error"]["code"], -32602);
            assert!(reply.get("result").is_none());
        }
        let no_meta = connection
            .dispatch(&frame(3, "tools/list", json!({})), &cfg)
            .unwrap();
        assert_eq!(no_meta["error"]["code"], -32602);
    }

    #[test]
    fn ssh_is_discoverable_without_a_project_only_after_local_opt_in() {
        let session = ReadConnection::new(None);
        let request = json!({"method":"tools/list"});
        let on =
            json!({"workspaces":{},"deviceAccess":{"ssh":{"enabled":true,"approvedHosts":[]}}});
        let off = json!({"workspaces":{},"deviceAccess":{"ssh":{"enabled":false}}});
        assert_eq!(
            session.base(&request, &off, &json!(1))["result"]["tools"],
            json!([])
        );
        let response = session.base(&request, &on, &json!(1));
        assert_eq!(response["result"]["tools"][0]["name"], crate::ssh_mcp::NAME);
    }

    #[test]
    fn serial_is_discoverable_without_a_project_only_after_local_opt_in() {
        let session = ReadConnection::new(None);
        let request = json!({"method":"tools/list"});
        let on =
            json!({"workspaces":{},"deviceAccess":{"serial":{"enabled":true,"approvedPorts":[]}}});
        let off = json!({"workspaces":{},"deviceAccess":{"serial":{"enabled":false}}});
        assert_eq!(
            session.base(&request, &off, &json!(1))["result"]["tools"],
            json!([])
        );
        let response = session.base(&request, &on, &json!(1));
        assert_eq!(
            response["result"]["tools"][0]["name"],
            crate::serial_mcp::NAME
        );
    }

    #[test]
    fn missing_envelope_refusal_is_private_pinned_stdio_only() {
        let meta = json!({crate::VERSION_KEY:crate::protocol::VERSION,
            crate::INFO_KEY:{"name":"fixture","version":"1"},crate::CAPS_KEY:{}});
        let mut session = ReadConnection::new(None);
        let bare = json!({"jsonrpc":"2.0","id":"old","method":"tools/list"});
        let call = |s: &mut ReadConnection<'_>, q: &Value| s.dispatch(q, &json!({})).unwrap();
        assert_eq!(call(&mut session, &bare)["error"]["code"], -32022);
        assert!(
            call(
                &mut session,
                &json!({"jsonrpc":"2.0","id":1,"method":"server/discover","params":{"_meta":meta}})
            )
            .get("result")
            .is_some()
        );
        assert_eq!(call(&mut session, &bare)["error"]["code"], -32022);
        let mut unknown = meta.clone();
        unknown[crate::VERSION_KEY] = json!("2099-01-01");
        assert_eq!(
            call(
                &mut session,
                &json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{"_meta":unknown}})
            )["error"]["code"],
            -32022
        );
        assert_eq!(call(&mut session, &bare)["error"]["code"], -32022);
        assert_eq!(
            call(
                &mut session,
                &json!({"jsonrpc":"2.0","id":3,"method":"tools/list","params":{"_meta":meta}})
            )["result"]["tools"],
            json!([])
        );
        let denied = call(&mut session, &bare);
        assert_eq!(denied["id"], "old");
        assert_eq!(denied["error"]["code"], -32602);
        assert!(denied.get("result").is_none());
        assert_eq!(
            call(
                &mut session,
                &json!({"jsonrpc":"2.0","id":4,"method":"tools/list","params":{"_meta":unknown}})
            )["error"]["code"],
            -32022
        );
        assert_eq!(
            call(&mut ReadConnection::new(None), &bare)["error"]["code"],
            -32022
        );
    }

    #[test]
    fn admitted_ping_and_prompts_list_only_change_static_denials() {
        let mut session = ReadConnection::new(None);
        let cfg = json!({});
        let create = |method: &str, id: Value, params: Value| json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        let meta = json!({crate::VERSION_KEY:crate::protocol::VERSION,
            crate::INFO_KEY:{"name":"fixture","version":"1"},crate::CAPS_KEY:{}});
        let call = |s: &mut ReadConnection<'_>, q: &Value| s.dispatch(q, &cfg).unwrap();
        let bare = create("ping", json!("probe"), json!({}));
        let new_modern = |method: &str| create(method, json!(1), json!({"_meta":meta}));
        let not_found = |id: Value| error(&id, -32601, "Method not found", None);
        assert_eq!(call(&mut session, &bare)["error"]["code"], -32022);
        assert!(call(&mut session, &new_modern("server/discover"))["result"].is_object());
        assert_eq!(call(&mut session, &bare)["error"]["code"], -32022);
        assert_eq!(
            call(&mut session, &new_modern("prompts/list")),
            not_found(json!(1))
        );
        assert_eq!(call(&mut session, &bare), not_found(json!("probe")));
        for params in [
            json!({}),
            json!({"_meta":{"io.modelcontextprotocol/protocolVersion":"1999-03-03"}}),
            json!({"_meta":{"io.modelcontextprotocol/clientCapabilities":[]}}),
        ] {
            let query = create("prompts/list", json!(2), params);
            assert_eq!(call(&mut session, &query), not_found(json!(2)));
        }
        let notification = json!({"jsonrpc":"2.0","method":"ping"});
        assert!(session.dispatch(&notification, &cfg).is_none());
        assert_eq!(
            call(&mut session, &create("ping", Value::Null, json!({})))["error"]["code"],
            -32600
        );
        assert_eq!(
            call(&mut session, &create("ping", json!(3), json!([])))["error"]["code"],
            -32602
        );
        for method in ["tools/list", "resources/list", "resources/read"] {
            let query = create(method, json!(4), json!({}));
            assert_eq!(call(&mut session, &query)["error"]["code"], -32602);
        }
        let unsupported = create("unrecognized", json!(5), json!({}));
        assert_eq!(call(&mut session, &unsupported)["error"]["code"], -32022);
        assert_eq!(
            call(&mut ReadConnection::new(None), &bare)["error"]["code"],
            -32022
        );
    }

    #[test]
    fn opening_version_diagnosis_changes_only_the_selected_refusal_data() {
        use crate::{CAPS_KEY, INFO_KEY, VERSION_KEY};
        let cfg = json!({});
        let mut stdio = ReadConnection::new(None);
        let mut request = json!({"jsonrpc":"2.0", "id":"opening", "method":"server/discover",
            "params":{"_meta":{VERSION_KEY:"2025-11-25",CAPS_KEY:{},
                INFO_KEY:{"name":"version-fixture","version":"1"}}}});
        let plain = validate_stdio(&request).unwrap_err();
        let mut expected = plain.clone();
        expected["error"]["data"]["requested"] = json!("2025-11-25");
        assert_eq!(stdio.dispatch(&request, &cfg), Some(expected));
        assert!(!stdio.modern_admitted);
        let prior = request.clone();
        let mut no_data = error(&json!("opening"), -32022, "existing refusal", None);
        let original = no_data.clone();
        annotate_refused_opening_discovery_version(&prior, false, &mut no_data);
        assert_eq!(no_data, original);
        for invalid in [
            json!(""),
            json!("not a revision"),
            json!("2025-1-25"),
            json!("2025-11-25\n"),
            json!("２０２５-11-25"),
            json!("2".repeat(129)),
            json!(20251125),
            Value::Null,
        ] {
            request["params"]["_meta"][VERSION_KEY] = invalid;
            let unaltered = validate_stdio(&request).unwrap_err();
            assert_eq!(stdio.dispatch(&request, &cfg), Some(unaltered));
        }
        request = prior.clone();
        request["params"]["_meta"][INFO_KEY]["name"] = json!("");
        let unaltered = validate_stdio(&request).unwrap_err();
        assert_eq!(stdio.dispatch(&request, &cfg), Some(unaltered));
        request = prior.clone();
        request["method"] = json!("resources/list");
        let unaltered = validate_stdio(&request).unwrap_err();
        assert_eq!(stdio.dispatch(&request, &cfg), Some(unaltered));
        request["params"]["_meta"][VERSION_KEY] = json!(crate::protocol::VERSION);
        assert!(stdio.dispatch(&request, &cfg).unwrap()["result"].is_object());
        assert!(stdio.modern_admitted);
        assert_eq!(stdio.dispatch(&prior, &cfg), Some(plain));
    }

    #[test]
    fn template_page_is_static_and_rejects_selectors() {
        assert!(valid_template_params(&json!({"_meta":{}})));
        assert!(valid_template_params(
            &json!({"cursor":"one page only","_meta":{}})
        ));
        for args in [
            json!({"cursor":42}),
            json!({"cursor":null}),
            json!({"uri":"relai://artifact/{token}"}),
            json!({"workspace":"not a selector"}),
            json!({"paths":["no.txt"]}),
            json!(null),
        ] {
            assert!(!valid_template_params(&args), "{args}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn no_grant_never_returns_a_contents_block() {
        let workspace = json!({});
        let mut session = ReadConnection::new(None);
        let meta = json!({crate::VERSION_KEY:crate::protocol::VERSION,
            crate::INFO_KEY:{"name":"fixture","version":"1"},crate::CAPS_KEY:{}});
        for method in ["resources/read", "tools/call"] {
            let params = if method == "resources/read" {
                json!({"uri":format!("{PREFIX}{}", "A".repeat(43)),"_meta":meta})
            } else {
                json!({"name":READ,"arguments":{"workspace":"one","asResource":true,"paths":["text.txt"]},"_meta":meta})
            };
            let wire = session
                .dispatch(
                    &json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}),
                    &workspace,
                )
                .unwrap();
            assert_eq!(wire["error"]["code"], -32602);
            assert!(wire.get("result").is_none());
            assert!(!wire.to_string().contains(PREFIX));
        }
    }
}
