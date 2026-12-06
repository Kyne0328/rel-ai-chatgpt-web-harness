//! Opt-in local dashboard setup routes for an explicit private fixture only.
//! This scope never authorizes MCP and is not a browser session or tunnel.
use crate::{
    onboarding::{Slot, Store},
    setup_config_start::StartupPrimary,
};
use axum::{
    Json, Router,
    body::to_bytes,
    extract::{Request, State},
    http::{HeaderMap, Method, StatusCode as Status, header},
    response::{IntoResponse, Response},
    routing::any,
};
use serde_json::{Value, json};
use std::{io, path::Path, sync::Arc};
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;

pub struct Setup {
    store: Store,
    bearer: String,
}
#[derive(Clone)]
struct RouteState {
    setup: Arc<Setup>,
    host: String,
    permit: Arc<Semaphore>,
}

impl Setup {
    /// Only allow a separate valid setup bearer; never accept a metadata/read credential.
    pub fn open(
        dir: &Path,
        bearer: String,
        metadata: &str,
        read: Option<&str>,
    ) -> io::Result<Self> {
        let valid =
            |s: &str| (32..=256).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_graphic());
        if !valid(&bearer)
            || !valid(metadata)
            || read.is_some_and(|s| !valid(s))
            || bool::from(bearer.as_bytes().ct_eq(metadata.as_bytes()))
            || read.is_some_and(|s| {
                bool::from(bearer.as_bytes().ct_eq(s.as_bytes()))
                    || bool::from(metadata.as_bytes().ct_eq(s.as_bytes()))
            })
        {
            return Err(io::Error::other(
                "Private setup requires distinct valid native bearer credentials.",
            ));
        }
        Ok(Self {
            store: Store::open(dir)?,
            bearer,
        })
    }

    /// Resolve optional read scope from a side-effect-free view first. Never rotate,
    /// quarantine or initialize config on a malformed repository read grant.
    pub fn start_config<T>(
        &self,
        preflight: impl FnOnce(&Value) -> Result<T, &'static str>,
    ) -> io::Result<(Value, T)> {
        let _lock = self.store.lock()?;
        let StartupPrimary { slot, current } = StartupPrimary::read(&self.store)?;
        let raw = match slot {
            Slot::Valid(value, _) => value,
            Slot::Missing => json!({}),
            Slot::Invalid(_) => match self.store.read_slot("config.json.bak")? {
                Slot::Valid(value, _) => value,
                _ => json!({}),
            },
        };
        let candidate = crate::config::normalize(&raw, &self.store.root, &self.store.root)
            .map_err(io::Error::other)?;
        let admission = preflight(&candidate).map_err(io::Error::other)?;
        if let Some(current) = current {
            current.verify(&self.store)?;
            return Ok((candidate, admission));
        }
        let config = self
            .store
            .load_config_locked(true)?
            .ok_or_else(|| io::Error::other("Missing fixture config."))?;
        if candidate != config {
            return Err(io::Error::other(
                "Private fixture config changed during startup.",
            ));
        }
        Ok((config, admission))
    }

    /// A deliberately small projection of 1.3.0's dashboardConnection. The
    /// private launch environment is never opened and no identifier, address,
    /// path, account, or untrusted profile string is ever placed in the response.
    fn connection_summary(&self) -> io::Result<Value> {
        let configured = match self.store.read_slot("connection.json")? {
            Slot::Missing => false,
            Slot::Valid(profile, _) => {
                let id = &profile["tunnelId"];
                crate::config::truthy(id)
                    && !crate::config::trim(&crate::config::string(id)).is_empty()
            }
            Slot::Invalid(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Invalid fixture connection profile.",
                ));
            }
        };
        // A valid static metadata bearer is required to construct Setup. A
        // configured tunnel id alone says nothing about a live account or tunnel.
        Ok(json!({
            "ok":true, "token":"set", "tunnelProvider":"openai-secure-mcp",
            "tunnelMode":if configured { "OpenAI Secure MCP Tunnel" } else { "not configured" },
            "mcpAuthentication":{"staticBearerConfigured":true}
        }))
    }

    pub fn routes(self, port: u16) -> Router {
        Router::new()
            .route("/api/connection", any(connection))
            .route("/api/onboarding/status", any(status))
            .route("/api/onboarding/complete", any(complete))
            .with_state(RouteState {
                setup: Arc::new(self),
                host: format!("127.0.0.1:{port}"),
                permit: Arc::new(Semaphore::new(1)),
            })
    }
}

fn one<'a>(map: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = map.get_all(name).iter();
    let first = values.next()?;
    if values.next().is_none() {
        first.to_str().ok()
    } else {
        None
    }
}
fn respond(code: Status, body: Value) -> Response {
    (code, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}
fn reject(code: Status, message: &str) -> Response {
    respond(code, json!({"ok":false,"error":message}))
}
#[derive(Clone, Copy)]
enum Route {
    Status,
    Complete,
    Connection,
}
async fn connection(State(s): State<RouteState>, req: Request) -> Response {
    handle(s, req, Route::Connection).await
}
async fn status(State(s): State<RouteState>, req: Request) -> Response {
    handle(s, req, Route::Status).await
}
async fn complete(State(s): State<RouteState>, req: Request) -> Response {
    handle(s, req, Route::Complete).await
}
async fn handle(s: RouteState, req: Request, route: Route) -> Response {
    let write = matches!(route, Route::Complete);
    let headers = req.headers();
    if req.uri().query().is_some()
        || one(headers, "host") != Some(s.host.as_str())
        || [
            "origin",
            "cookie",
            "forwarded",
            "x-forwarded-for",
            "x-forwarded-host",
            "x-forwarded-proto",
        ]
        .iter()
        .any(|key| headers.contains_key(*key))
    {
        return reject(
            Status::FORBIDDEN,
            "Only direct native loopback requests are accepted.",
        );
    }
    let presented = one(headers, "authorization")
        .and_then(|a| a.strip_prefix("Bearer "))
        .unwrap_or("");
    if !bool::from(s.setup.bearer.as_bytes().ct_eq(presented.as_bytes())) {
        let mut resp = reject(Status::UNAUTHORIZED, "Unauthorized");
        resp.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            header::HeaderValue::from_static("Bearer"),
        );
        return resp;
    }
    let expected = if write { Method::POST } else { Method::GET };
    if *req.method() != expected {
        let mut resp = reject(Status::METHOD_NOT_ALLOWED, "Method not allowed.");
        resp.headers_mut().insert(
            header::ALLOW,
            header::HeaderValue::from_static(if write { "POST" } else { "GET" }),
        );
        return resp;
    }
    if write
        && !one(headers, "content-type").is_some_and(|s| {
            s.split(';')
                .next()
                .is_some_and(|m| m.trim().eq_ignore_ascii_case("application/json"))
        })
    {
        return reject(Status::UNSUPPORTED_MEDIA_TYPE, "Expected application/json.");
    }
    // No blocking file work takes place until after all authorization and shape checks.
    let limit = if write { 8 * 1024 } else { 0 };
    let bytes = match to_bytes(req.into_body(), limit).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return reject(
                Status::PAYLOAD_TOO_LARGE,
                "Unexpected or oversized request body.",
            );
        }
    };
    let payload = if write {
        match serde_json::from_slice::<Value>(&bytes) {
            Ok(value) if value.is_object() => Some(value),
            _ => return reject(Status::BAD_REQUEST, "Expected a JSON object."),
        }
    } else {
        None
    };
    let Ok(permit) = s.permit.try_acquire_owned() else {
        return reject(Status::SERVICE_UNAVAILABLE, "Private setup is busy.");
    };
    // Retain the permit until the blocking operation finishes even if the request is cancelled.
    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        match (route, payload) {
            (Route::Complete, Some(input)) => s.setup.store.finish_setup(&input),
            (Route::Connection, None) => s.setup.connection_summary(),
            (Route::Status, None) => s.setup.store.existing_setup_status().map(|mut value| {
                value["ok"] = json!(true);
                value
            }),
            _ => Err(io::Error::other("Invalid setup request.")),
        }
    })
    .await;
    match result {
        Ok(Ok(value)) => respond(Status::OK, value),
        Ok(Err(error)) if error.kind() == io::ErrorKind::WouldBlock => {
            reject(Status::SERVICE_UNAVAILABLE, "Private setup is busy.")
        }
        _ => reject(
            Status::CONFLICT,
            "Private setup state could not be used safely.",
        ),
    }
}
