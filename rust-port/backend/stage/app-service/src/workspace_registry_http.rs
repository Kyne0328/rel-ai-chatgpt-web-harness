//! Explicit native-loopback fixture transport for registry metadata only.
//! No MCP, routes for any other profile, browser session or tunnel.
use crate::{onboarding::Store, workspace_registry};
use axum::{
    Json, Router,
    body::to_bytes,
    extract::{Request, State},
    http::{HeaderMap, Method, StatusCode as Status, header},
    response::{IntoResponse, Response},
    routing::any,
};
use serde_json::{Value, json};
use std::{
    io,
    net::{Ipv4Addr, SocketAddrV4},
    path::Path,
    sync::Arc,
};
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;

const MAX_EDIT: usize = 64 * 1024;
const ROUTE: &str = "/api/workspaces/metadata";

pub struct Endpoint {
    store: Store,
    token: String,
}
#[derive(Clone)]
struct Route {
    endpoint: Arc<Endpoint>,
    host: String,
    permit: Arc<Semaphore>,
}

impl Endpoint {
    pub fn open(directory: &Path, token: String) -> io::Result<Self> {
        if !(32..=256).contains(&token.len()) || !token.bytes().all(|v| v.is_ascii_graphic()) {
            return Err(io::Error::other(
                "A valid private setup bearer is required.",
            ));
        }
        let store = Store::open(directory)?;
        // The synthetic registry marker, policy and stored directory scope all
        // have to match. A generic private config or connection profile is not enough.
        workspace_registry::list(&store)?;
        Ok(Self { store, token })
    }

    pub fn router(self, port: u16) -> Router {
        Router::new().route(ROUTE, any(handle)).with_state(Route {
            endpoint: Arc::new(self),
            host: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port).to_string(),
            permit: Arc::new(Semaphore::new(1)),
        })
    }
}

fn one<'a>(h: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut entries = h.get_all(name).iter();
    let item = entries.next()?;
    if entries.next().is_none() {
        item.to_str().ok()
    } else {
        None
    }
}
fn response(code: Status, object: Value) -> Response {
    (code, [(header::CACHE_CONTROL, "no-store")], Json(object)).into_response()
}
fn fail(code: Status, msg: &str) -> Response {
    response(code, json!({"ok":false,"error":msg}))
}

async fn handle(State(state): State<Route>, request: Request) -> Response {
    let headers = request.headers();
    if request.uri().query().is_some()
        || one(headers, "host") != Some(&state.host)
        || headers.keys().any(|key| {
            let name = key.as_str();
            matches!(
                name,
                "origin" | "cookie" | "forwarded" | "via" | "proxy-authorization"
            ) || name.starts_with("x-forwarded-")
                || name.starts_with("sec-fetch-")
        })
    {
        return fail(
            Status::FORBIDDEN,
            "Only direct native loopback requests are accepted.",
        );
    }
    let provided = one(headers, "authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    if !bool::from(state.endpoint.token.as_bytes().ct_eq(provided.as_bytes())) {
        let mut response = fail(Status::UNAUTHORIZED, "Unauthorized");
        response.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            header::HeaderValue::from_static("Bearer"),
        );
        return response;
    }
    let edit = match *request.method() {
        Method::GET => false,
        Method::POST => true,
        _ => {
            let mut response = fail(Status::METHOD_NOT_ALLOWED, "Method not allowed.");
            response
                .headers_mut()
                .insert(header::ALLOW, header::HeaderValue::from_static("GET, POST"));
            return response;
        }
    };
    if edit
        && !one(headers, "content-type").is_some_and(|v| {
            v.split(';')
                .next()
                .is_some_and(|s| s.trim().eq_ignore_ascii_case("application/json"))
        })
    {
        return fail(Status::UNSUPPORTED_MEDIA_TYPE, "Expected application/json.");
    }
    let body = match to_bytes(request.into_body(), if edit { MAX_EDIT } else { 0 }).await {
        Ok(body) => body,
        Err(_) => {
            return fail(
                Status::PAYLOAD_TOO_LARGE,
                "Unexpected or oversized request body.",
            );
        }
    };
    let payload = if edit {
        match serde_json::from_slice::<Value>(&body) {
            Ok(value) if value.is_object() => Some(value),
            _ => return fail(Status::BAD_REQUEST, "Expected a JSON object."),
        }
    } else {
        None
    };
    let Ok(permit) = state.permit.try_acquire_owned() else {
        return fail(
            Status::SERVICE_UNAVAILABLE,
            "The fixture metadata store is busy.",
        );
    };
    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let store = &state.endpoint.store;
        match payload {
            Some(input) => workspace_registry::edit(store, &input),
            None => workspace_registry::list(store),
        }
    })
    .await;
    match result {
        Ok(Ok(mut value)) => {
            value["syntheticFixture"] = json!(true);
            value["metadataOnly"] = json!(true);
            value["toolAccessGranted"] = json!(false);
            value["projectFilesChanged"] = json!(false);
            response(Status::OK, value)
        }
        Ok(Err(error)) if error.kind() == io::ErrorKind::WouldBlock => fail(
            Status::SERVICE_UNAVAILABLE,
            "The fixture metadata store is busy.",
        ),
        _ => fail(
            Status::CONFLICT,
            "The registry could not use those fixture metadata settings safely.",
        ),
    }
}
