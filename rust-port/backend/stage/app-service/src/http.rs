//! The experimental HTTP transport is loopback-only and read-only.
//! It deliberately does not implement legacy sessions, events, or tunnel access.
use crate::{mcp, protocol, repo_read::ReadGrant};
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use subtle::ConstantTimeEq;

#[derive(Clone)]
struct Preview {
    cfg: Arc<Value>,
    token: Arc<str>,
    host: Arc<str>,
    read: Option<Arc<ScopedRead>>,
    release: bool,
    #[cfg(target_os = "linux")]
    work: Option<Arc<ScopedWork>>,
    #[cfg(target_os = "linux")]
    local_read_evidence: Option<LocalReadEvidence>,
}

#[cfg(target_os = "linux")]
struct ScopedWork {
    session: crate::released_work_session::LoopbackWork,
    occupied: AtomicBool,
}

/// A one-bit, process-lifetime receipt. No identities, counts, file
/// contents, tokens, timing or principal metadata are ever retained.
#[cfg(target_os = "linux")]
#[derive(Clone, Default)]
pub struct LocalReadEvidence(Arc<AtomicBool>);

#[cfg(target_os = "linux")]
impl LocalReadEvidence {
    pub fn observed(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
    fn record(&self, message: &Value, response: Option<&Value>) {
        if self.observed() || message["params"]["name"] != crate::released_read::NAME {
            return;
        }
        let Some(result) = response.and_then(|v| v.get("result")) else { return; };
        let body = &result["structuredContent"];
        if result["isError"] == false && body["ok"] == true
            && body["skipped"].as_array().is_some_and(Vec::is_empty)
            && body["items"].as_array().is_some_and(|items| {
                !items.is_empty() && items.iter().any(|item| {
                    item["content"].as_str().is_some_and(|text| !text.is_empty())
                })
            })
        {
            self.0.store(true, Ordering::Release);
        }
    }
}

// This is an HTTP wire projection only. The internal explicit empty list
// remains available to LocalReadEvidence before this adapter runs.
fn omit_empty_compact_read_skips(released: bool, message: &Value, response: &mut Option<Value>) {
    if !released
        || message["method"] != "tools/call"
        || message["params"]["name"] != "relai_read"
        || message["params"]["arguments"]["guidanceMode"] != "compact"
    {
        return;
    }
    let Some(result) = response.as_mut().and_then(|frame| frame.get_mut("result")) else {
        return;
    };
    if result["isError"] != false {
        return;
    }
    let Some(body) = result
        .get_mut("structuredContent")
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    let Some(count @ (1 | 2)) = body.get("requestedCount").and_then(Value::as_u64) else {
        return;
    };
    if body.get("ok").and_then(Value::as_bool) != Some(true)
        || body.get("returnedCount").and_then(Value::as_u64) != Some(count)
        || body.get("partial").is_some_and(|value| value != false)
        || body.get("truncated").is_some_and(|value| value != false)
        || !body
            .get("skipped")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
    {
        return;
    }
    let Some(items) = body.get("items").and_then(Value::as_array) else {
        return;
    };
    if items.len() as u64 == count
        && items.iter().all(|item| {
            item["type"] == "file"
                && item["truncated"] == false
                && item["content"].as_str().is_some_and(|text| !text.is_empty())
        })
    {
        body.remove("skipped");
    }
}

struct ScopedRead {
    token: String,
    grant: ReadGrant,
    occupied: Arc<AtomicBool>,
}

#[derive(Clone, Copy)]
enum Scope<'a> {
    Metadata,
    Read(&'a ScopedRead),
    #[cfg(target_os = "linux")]
    Work,
}

impl Scope<'_> {
    fn grant(&self) -> Option<&ReadGrant> {
        match self {
            Self::Metadata => None,
            Self::Read(read) => Some(&read.grant),
            #[cfg(target_os = "linux")]
            Self::Work => None,
        }
    }
}

pub fn preview_router(
    config: Value,
    token: String,
    port: u16,
    scoped_read: Option<(String, ReadGrant)>,
) -> Result<Router, &'static str> {
    let valid_token = |token: &str| {
        (32..=256).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_graphic())
    };
    if !valid_token(&token) {
        return Err("HTTP preview requires a 32–256 character visible ASCII bearer token.");
    }
    let read = scoped_read
        .map(|(read_token, grant)| {
            if !valid_token(&read_token)
                || bool::from(read_token.as_bytes().ct_eq(token.as_bytes()))
            {
                return Err("Scoped HTTP read requires a distinct valid bearer token.");
            }
            Ok(Arc::new(ScopedRead {
                token: read_token,
                grant,
                occupied: Arc::new(AtomicBool::new(false)),
            }))
        })
        .transpose()?;
    let host = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port).to_string();
    Ok(Router::new()
        .route("/mcp", axum::routing::any(handle))
        .route("/health", axum::routing::any(health))
        .with_state(Preview {
            cfg: Arc::new(config),
            token: token.into(),
            host: host.into(),
            read,
            release: false,
            #[cfg(target_os = "linux")]
            work: None,
            #[cfg(target_os = "linux")]
            local_read_evidence: None,
        }))
}

#[cfg(target_os = "linux")]
pub fn release_router(
    config: Value,
    token: String,
    port: u16,
    granted: Option<ReadGrant>,
    work: Option<crate::released_work_session::LoopbackWork>,
    local_read_evidence: Option<LocalReadEvidence>,
) -> Result<(Router, Option<crate::repository_lane::RepositoryLane>), &'static str> {
    if !(32..=256).contains(&token.len()) || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("The normal local MCP listener requires a strong visible ASCII bearer token.");
    }
    if work
        .as_ref()
        .is_some_and(|session| session.authorizes(&token))
    {
        return Err("Work authorization must be independent from file and MCP authorization.");
    }
    let work = work.map(|session| {
        Arc::new(ScopedWork {
            session,
            occupied: AtomicBool::new(false),
        })
    });
    let read = granted.map(|grant| {
        Arc::new(ScopedRead {
            token: token.clone(),
            grant,
            occupied: Arc::new(AtomicBool::new(false)),
        })
    });
    let repository_lane = read.as_ref().and_then(|read| {
        crate::repository_lane::RepositoryLane::observe(
            read.grant.released_workspace_alias(),
            &read.occupied,
        )
    });
    let router = Router::new()
        .route("/mcp", axum::routing::any(handle))
        .with_state(Preview {
            host: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)
                .to_string()
                .into(),
            cfg: Arc::new(config),
            token: token.into(),
            read,
            release: true,
            work,
            local_read_evidence,
        });
    Ok((router, repository_lane))
}

fn dispatch(
    app: &Preview,
    message: &Value,
    id: &Value,
    grant: Option<&ReadGrant>,
) -> Option<Value> {
    #[cfg(target_os = "linux")]
    if app.release {
        return mcp::dispatch_release_http(message, &app.cfg, id, grant);
    }
    mcp::dispatch_with_grant(message, &app.cfg, id, grant)
}

fn one<'a>(headers: &'a HeaderMap, key: &str) -> Option<&'a str> {
    let all = headers.get_all(key);
    let mut values = all.iter();
    let first = values.next()?;
    if values.next().is_some() {
        return None;
    }
    first.to_str().ok()
}

fn present(headers: &HeaderMap, key: &str) -> bool {
    headers.contains_key(key)
}

fn duplicate(headers: &HeaderMap, key: &str) -> bool {
    headers.get_all(key).iter().count() > 1
}

fn failure(status: StatusCode, id: &Value, code: i32, msg: &str, data: Option<Value>) -> Response {
    (status, axum::Json(mcp::error(id, code, msg, data))).into_response()
}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn health(State(app): State<Preview>, request: Request) -> Response {
    let headers = request.headers();
    let null = &Value::Null;
    let response = if one(headers, "host") != Some(&app.host)
        || [
            "origin",
            "cookie",
            "forwarded",
            "x-forwarded-for",
            "x-forwarded-host",
            "x-forwarded-proto",
        ]
        .iter()
        .any(|key| present(headers, key))
        || request.uri().query().is_some()
    {
        failure(
            StatusCode::FORBIDDEN,
            null,
            -32000,
            "Only native loopback health checks are accepted.",
            None,
        )
    } else if request.method() != Method::GET {
        let mut response = failure(
            StatusCode::METHOD_NOT_ALLOWED,
            null,
            -32600,
            "Expected GET.",
            None,
        );
        response
            .headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("GET"));
        response
    } else {
        // Do not infer the browser, tunnel, or connection state from a bound socket.
        // This endpoint is intentionally independent of grants/config contents.
        axum::Json(json!({
            "ok":true,"name":"rel-ai-mcp-rust-preview","version":env!("CARGO_PKG_VERSION"),
            "transports":["streamable-http"],"serverStatus":"ready",
            "auth":"bearer","scope":"localTransportOnly"
        }))
        .into_response()
    };
    no_store(response)
}

async fn handle(State(app): State<Preview>, request: Request) -> Response {
    no_store(handle_inner(app, request).await)
}

async fn handle_inner(app: Preview, request: Request) -> Response {
    use StatusCode as S;
    let headers = request.headers();
    let null = &Value::Null;
    if one(headers, "host") != Some(&app.host)
        || present(headers, "origin")
        || (app.release
            && (request.uri().query().is_some()
                || [
                    "cookie",
                    "forwarded",
                    "x-forwarded-host",
                    "x-forwarded-for",
                    "x-forwarded-proto",
                ]
                .iter()
                .any(|key| present(headers, key))))
    {
        return failure(
            S::FORBIDDEN,
            null,
            -32000,
            "Only native loopback requests are accepted.",
            None,
        );
    }
    let candidate = one(headers, "authorization")
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or_default();
    let scope = if (!app.release || app.read.is_none())
        && bool::from(candidate.as_bytes().ct_eq(app.token.as_bytes()))
    {
        Some(Scope::Metadata)
    } else {
        app.read
            .as_deref()
            .filter(|read| bool::from(candidate.as_bytes().ct_eq(read.token.as_bytes())))
            .map(Scope::Read)
    };
    #[cfg(target_os = "linux")]
    let scope = scope.or_else(|| {
        app.work
            .as_ref()
            .filter(|work| work.session.authorizes(candidate))
            .map(|_| Scope::Work)
    });
    let Some(scope) = scope else {
        let mut response = failure(S::UNAUTHORIZED, null, -32001, "Unauthorized", None);
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        return response;
    };
    if request.method() != Method::POST {
        let mut response = failure(
            S::METHOD_NOT_ALLOWED,
            null,
            -32600,
            "Method not allowed. MCP 2026-07-28 uses stateless POST requests only.",
            None,
        );
        response
            .headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("POST"));
        return response;
    }
    if !one(headers, "content-type")
        .and_then(|s| s.split(';').next())
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("application/json"))
    {
        return failure(
            S::UNSUPPORTED_MEDIA_TYPE,
            null,
            -32600,
            "Expected application/json.",
            None,
        );
    }
    let (parts, body) = request.into_parts();
    let bytes = match to_bytes(body, mcp::MAX_FRAME as usize).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return failure(
                S::PAYLOAD_TOO_LARGE,
                null,
                -32600,
                "Request body exceeds preview limit or could not be read.",
                None,
            );
        }
    };
    let message: Value = match serde_json::from_slice(&bytes) {
        Ok(message) => message,
        Err(_) => return failure(S::BAD_REQUEST, null, -32700, "Parse error", None),
    };
    let id = match protocol::validate_request(&message) {
        Ok(protocol::Envelope::Request(id)) => Some(id),
        Ok(protocol::Envelope::Notification) => None,
        Err(error) => return failure(S::BAD_REQUEST, null, error.code, error.message, None),
    };
    if let Err((code, msg, data)) = check_headers(&parts.headers, &message) {
        return failure(S::BAD_REQUEST, id.unwrap_or(null), code, &msg, data);
    }
    let result = if let Some(id) = id {
        #[cfg(target_os = "linux")]
        if let Scope::Work = scope {
            let credential = one(&parts.headers, "authorization")
                .and_then(|v| v.strip_prefix("Bearer "))
                .unwrap_or_default();
            return dispatch_owned_work(app, message.clone(), id.clone(), credential.to_owned())
                .await;
        }
        if message["method"] == "tools/call" && matches!(scope, Scope::Read(_)) {
            let read = Arc::clone(app.read.as_ref().expect("read scope has state"));
            if read.occupied.swap(true, Ordering::AcqRel) {
                return failure(
                    S::SERVICE_UNAVAILABLE,
                    id,
                    -32000,
                    "Scoped read is busy.",
                    None,
                );
            }
            struct Permit(Arc<ScopedRead>);
            impl Drop for Permit {
                fn drop(&mut self) {
                    self.0.occupied.store(false, Ordering::Release);
                }
            }
            let permit = Permit(read);
            let id = id.clone();
            let error_id = id.clone();
            #[cfg(target_os = "linux")]
            let evidence = app.local_read_evidence.clone();
            // Keep potentially blocking file I/O off the async router. The permit stays
            // with the operation if the request/client goes away.
            match tokio::task::spawn_blocking(move || {
                let mut response = dispatch(&app, &message, &id, Some(&permit.0.grant));
                #[cfg(target_os = "linux")]
                if let Some(evidence) = evidence {
                    evidence.record(&message, response.as_ref());
                }
                omit_empty_compact_read_skips(app.release, &message, &mut response);
                drop(permit);
                response
            })
            .await
            {
                Ok(response) => response,
                Err(_) => {
                    return failure(
                        S::INTERNAL_SERVER_ERROR,
                        &error_id,
                        -32603,
                        "Scoped read failed.",
                        None,
                    );
                }
            }
        } else {
            dispatch(&app, &message, id, scope.grant())
        }
    } else {
        None
    };
    match result {
        Some(value) => (S::OK, axum::Json(value)).into_response(),
        None => Response::builder()
            .status(S::NO_CONTENT)
            .body(Body::empty())
            .expect("valid response"),
    }
}
#[cfg(target_os = "linux")]
async fn dispatch_owned_work(
    app: Preview,
    message: Value,
    id: Value,
    credential: String,
) -> Response {
    let Some(work) = app.work else {
        return failure(
            StatusCode::UNAUTHORIZED,
            &Value::Null,
            -32001,
            "Unauthorized",
            None,
        );
    };
    if work.occupied.swap(true, Ordering::AcqRel) {
        return failure(
            StatusCode::SERVICE_UNAVAILABLE,
            &id,
            -32000,
            "Scoped Work is busy.",
            None,
        );
    }
    struct Permit(Arc<ScopedWork>);
    impl Drop for Permit {
        fn drop(&mut self) {
            self.0.occupied.store(false, Ordering::Release);
        }
    }
    let permit = Permit(work);
    let error_id = id.clone();
    let output = tokio::task::spawn_blocking(move || {
        let result = mcp::dispatch_work(&message, &id, |args, hint| {
            permit.0.session.call_wire(&credential, args, hint)
        });
        drop(permit);
        result
    })
    .await;
    match output {
        Ok(value) => (StatusCode::OK, axum::Json(value)).into_response(),
        Err(_) => failure(
            StatusCode::INTERNAL_SERVER_ERROR,
            &error_id,
            -32603,
            "Scoped Work could not complete.",
            None,
        ),
    }
}

type HeaderFailure = (i32, String, Option<Value>);

fn check_headers(h: &HeaderMap, message: &Value) -> Result<(), HeaderFailure> {
    let method = message["method"].as_str().unwrap_or_default();
    let err = |code, msg: &str| (code, msg.into(), None);
    if present(h, "mcp-session-id") {
        return Err(err(
            -32600,
            "Mcp-Session-Id is not supported by MCP 2026-07-28.",
        ));
    }
    if matches!(method, "initialize" | "notifications/initialized") {
        return Err((
            -32601,
            format!(
                "Initialize lifecycle methods are not valid inside a modern MCP request envelope: {method}."
            ),
            None,
        ));
    }
    if ["mcp-protocol-version", "mcp-method", "mcp-name"]
        .iter()
        .any(|key| duplicate(h, key))
    {
        return Err(err(-32020, "Duplicate MCP headers are not accepted."));
    }
    let version = one(h, "mcp-protocol-version").unwrap_or("missing");
    if version != protocol::VERSION {
        return Err((
            -32022,
            format!("Unsupported protocol version: {version}."),
            Some(json!({"supported":[protocol::VERSION],"requested":version})),
        ));
    }
    if one(h, "mcp-method") != Some(method) {
        return Err(err(
            -32020,
            "Mcp-Method header does not match the JSON-RPC method.",
        ));
    }
    let params = &message["params"];
    let meta = params["_meta"]
        .as_object()
        .ok_or_else(|| err(-32602, "Modern MCP requests require params._meta."))?;
    if meta.get(mcp::VERSION_KEY).and_then(Value::as_str) != Some(protocol::VERSION) {
        return Err(err(
            -32020,
            "Request protocol metadata does not match MCP-Protocol-Version.",
        ));
    }
    if let Some(client) = meta.get(mcp::INFO_KEY)
        && (!client.is_object()
            || ["name", "version"]
                .iter()
                .any(|key| client[*key].as_str().is_none_or(|s| s.trim().is_empty())))
    {
        return Err((
            -32602,
            format!(
                "When present, {} must include name and version.",
                mcp::INFO_KEY
            ),
            None,
        ));
    }
    if !meta.get(mcp::CAPS_KEY).is_some_and(Value::is_object) {
        return Err((
            -32602,
            format!("Request metadata must include {}.", mcp::CAPS_KEY),
            None,
        ));
    }
    let target = match method {
        "tools/call" | "prompts/get" | "events/subscribe" | "events/unsubscribe" => {
            params["name"].as_str()
        }
        "resources/read" | "resources/subscribe" | "resources/unsubscribe" => {
            params["uri"].as_str()
        }
        _ => None,
    }
    .filter(|name| !name.is_empty());
    if let Some(target) = target {
        if one(h, "mcp-name") != Some(target) {
            return Err(err(
                -32020,
                "Mcp-Name header does not match the named request target.",
            ));
        }
    } else if present(h, "mcp-name") {
        return Err(err(
            -32020,
            "Mcp-Name is only valid for a named MCP request.",
        ));
    }
    if h.keys().any(|name| name.as_str().starts_with("mcp-param-")) {
        return Err(err(
            -32020,
            "Mcp-Param-* headers are not declared by this server.",
        ));
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod local_read_tests {
    use super::*;

    #[test]
    fn compact_read_omits_skips_on_wire_only_after_normal_evidence() {
        let call = json!({
            "method":"tools/call","params":{
                "name":"relai_read","arguments":{"guidanceMode":"compact"}
            }
        });
        let full = json!({
            "jsonrpc":"2.0","id":"fixture","result":{"isError":false,"structuredContent":{
                "ok":true,"requestedCount":1,"returnedCount":1,"skipped":[],
                "items":[{"type":"file","content":"café fixture bytes","truncated":false}]
            }}
        });
        let evidence = LocalReadEvidence::default();
        let mut visible = Some(full.clone());
        assert!(!evidence.observed());
        evidence.record(&call, visible.as_ref());
        omit_empty_compact_read_skips(true, &call, &mut visible);
        let mut expected = full.clone();
        expected["result"]["structuredContent"]
            .as_object_mut()
            .unwrap()
            .remove("skipped");
        assert_eq!(visible, Some(expected));
        assert!(evidence.observed());

        let unchanged = |released: bool, message: &Value, mut response: Option<Value>| {
            let original = response.clone();
            omit_empty_compact_read_skips(released, message, &mut response);
            assert_eq!(response, original);
        };
        unchanged(false, &call, Some(full.clone()));
        unchanged(true, &call, None);
        unchanged(true, &json!({"method":"GET","path":"/public/dashboard.css"}), Some(full.clone()));
        unchanged(true, &json!({"method":"tools/call","params":{"name":"relai_snapshot",
            "arguments":{"guidanceMode":"compact"}}}), Some(full.clone()));
        unchanged(true, &json!({"method":"tools/call","params":{"name":"relai_read",
            "arguments":{}}}), Some(full.clone()));

        let mut two = full.clone();
        let body = &mut two["result"]["structuredContent"];
        body["requestedCount"] = json!(2);
        body["returnedCount"] = json!(2);
        body["items"].as_array_mut().unwrap().push(
            json!({"type":"file","content":"second scoped fixture","truncated":false})
        );
        let evidence = LocalReadEvidence::default();
        let mut visible = Some(two.clone());
        evidence.record(&call, visible.as_ref());
        omit_empty_compact_read_skips(true, &call, &mut visible);
        let mut expected = two.clone();
        expected["result"]["structuredContent"].as_object_mut().unwrap().remove("skipped");
        assert_eq!(visible, Some(expected));
        assert!(evidence.observed());

        for invalid_second in [
            json!({"type":"file","content":"","truncated":false}),
            json!({"type":"file","content":"second scoped fixture","truncated":true}),
            json!({"type":"directory","content":"synthetic entry","truncated":false}),
        ] {
            let mut other = two.clone();
            other["result"]["structuredContent"]["items"][1] = invalid_second;
            unchanged(true, &call, Some(other));
        }
        let mut three = two.clone();
        let body = &mut three["result"]["structuredContent"];
        body["requestedCount"] = json!(3);
        body["returnedCount"] = json!(3);
        body["items"].as_array_mut().unwrap().push(
            json!({"type":"file","content":"third scoped fixture","truncated":false})
        );
        unchanged(true, &call, Some(three));

        for (path, value) in [
            ("/result/isError", json!(true)),
            ("/result/structuredContent/ok", json!(false)),
            ("/result/structuredContent/skipped", json!([{"path":"fixture-only"}])),
            ("/result/structuredContent/skipped", Value::Null),
            ("/result/structuredContent/requestedCount", json!(2)),
            ("/result/structuredContent/items/0/type", json!("directory")),
            ("/result/structuredContent/items/0/content", json!("")),
            ("/result/structuredContent/items/0/truncated", json!(true)),
        ] {
            let mut other = full.clone();
            *other.pointer_mut(path).unwrap() = value;
            unchanged(true, &call, Some(other));
        }
        for field in ["partial", "truncated"] {
            let mut other = full.clone();
            other["result"]["structuredContent"][field] = json!(true);
            unchanged(true, &call, Some(other));
        }
    }

    #[test]
    fn evidence_requires_real_nonempty_unskipped_success_and_is_monotonic() {
        let state = LocalReadEvidence::default();
        let read = json!({"params":{"name":"relai_read"}});
        let list = json!({"params":{"name":"relai_snapshot"}});
        let good = json!({"result":{"isError":false,"structuredContent":{
            "ok":true,"skipped":[],"items":[{"content":"authorized fixture bytes"}]
        }}});
        let mut bad = good.clone();
        bad["result"]["structuredContent"]["skipped"] = json!([{"path":"fixture-only"}]);
        state.record(&read, Some(&bad));
        bad = good.clone();
        bad["result"]["structuredContent"]["items"][0]["content"] = json!("");
        state.record(&read, Some(&bad));
        state.record(&list, Some(&good));
        state.record(&read, None);
        state.record(&read, Some(&json!({"error":{"code":-32001}})));
        assert!(!state.observed());
        state.record(&read, Some(&good));
        let observer = state.clone();
        state.record(&read, None);
        assert!(observer.observed());
        assert!(!LocalReadEvidence::default().observed());
    }
}
