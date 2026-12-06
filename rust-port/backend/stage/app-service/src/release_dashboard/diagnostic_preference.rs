//! Stock Settings -> Privacy & data -> Diagnostics boolean. This is local
//! persisted consent only; this private Rust role has no exporter or delivery.
use super::{
    Dashboard, auth_failure, authorize, browse_bootstrap::PeerLease, digest, header_one,
    locked_response,
};
use axum::{
    Json,
    extract::Request,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use relai_rust::normal_config::{DiagnosticPreference, OwnedDefaultStorage};
use serde::Deserialize;
use serde_json::json;
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;

pub(super) const ROUTE: &str = "/api/telemetry";
const MAX_BODY: usize = 128;
const UNAVAILABLE: &str = "Diagnostic telemetry settings could not be confirmed.";

#[derive(Clone)]
pub(super) struct Store {
    layout: Arc<OwnedDefaultStorage>,
    owner: PeerLease,
    sample: Arc<Semaphore>,
}
impl Store {
    pub(super) fn new(layout: OwnedDefaultStorage, owner: PeerLease) -> Self {
        Self {
            layout: Arc::new(layout),
            owner,
            sample: Arc::new(Semaphore::new(1)),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Input {
    diagnostics_enabled: bool,
}
fn reply(local: DiagnosticPreference) -> Response {
    Json(json!({
        "ok":true,
        "settings":{
            "diagnosticsEnabled":local.enabled,"diagnosticsActive":false,
            "diagnosticsLastAttemptAt":"","diagnosticsLastSuccessAt":"","diagnosticsLastFailureAt":"",
            "diagnosticsPendingFailureReports":0,"diagnosticsFailureStorageDrops":0,
            "diagnosticsBatchesAttempted":0,"diagnosticsBatchesDelivered":0,"diagnosticsBatchesFailed":0,
            "diagnosticsReplayedFailureReports":0,"endpointConfigured":local.endpoint_configured,
            "sampleRatio":local.sample_ratio,
            "usageReportingRequired":true,"usageReportingConfigured":false,"usageReportingActive":false,
            "usageLastAttemptAt":"","usageLastSuccessAt":"","usageLastFailureAt":""
        }
    })).into_response()
}
fn unavailable() -> Response {
    locked_response(StatusCode::SERVICE_UNAVAILABLE, UNAVAILABLE)
}
fn refused() -> Response {
    locked_response(
        StatusCode::FORBIDDEN,
        "Only the current native Dashboard can save this preference.",
    )
}
fn unconfirmed() -> Response {
    (StatusCode::SERVICE_UNAVAILABLE,Json(json!({
        "ok":false,"outcomeUnknown":true,"errorCode":"dashboard_action_unconfirmed",
        "error":"No confirmation received. Refresh Diagnostic telemetry settings before trying again."
    }))).into_response()
}
fn current(app: &Dashboard, lease: &PeerLease, nonce: &[u8; 32], require_commit: bool) -> bool {
    app.session.lock().ok().is_some_and(|state| {
        let cookie = state.cookie.filter(|(active, issued)| {
            bool::from(active.ct_eq(nonce)) && issued.elapsed() < super::SESSION_LIFETIME
        });
        if require_commit {
            // The existing independently verified top-level native Dashboard
            // binding (also used by the Setup Guide), not an HTTP claim.
            lease.owns_setup_session(Instant::now(), cookie)
        } else {
            cookie.is_some() && lease.live()
        }
    })
}
pub(super) async fn get(app: &Dashboard, cookie: &str) -> Response {
    let Some(store) = app.diagnostic_preference.as_ref() else {
        return unavailable();
    };
    let nonce = digest(cookie);
    if !current(app, &store.owner, &nonce, false) {
        return auth_failure();
    }
    let Ok(permit) = store.sample.clone().try_acquire_owned() else {
        return unavailable();
    };
    let app = app.clone();
    let store = store.clone();
    let job = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        current(&app, &store.owner, &nonce, false)
            .then(|| store.layout.diagnostic_preference().ok())
            .flatten()
            .filter(|_| current(&app, &store.owner, &nonce, false))
    });
    match tokio::time::timeout(Duration::from_secs(1), job).await {
        Ok(Ok(Some(preference))) => reply(preference),
        _ => unavailable(),
    }
}
pub(super) async fn save(app: &Dashboard, req: Request) -> Response {
    let Some(auth) = authorize(app, &req, false) else {
        return auth_failure();
    };
    if header_one(req.headers(), "origin") != Some(&app.origin) || req.uri().query().is_some() {
        return refused();
    }
    let Some(store) = app.diagnostic_preference.as_ref() else {
        return refused();
    };
    let nonce = digest(&auth.cookie);
    if !current(app, &store.owner, &nonce, true) {
        return refused();
    }
    if header_one(req.headers(), "content-type") != Some("application/json") {
        return locked_response(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Expected application/json.",
        );
    }
    let body = match tokio::time::timeout(
        Duration::from_secs(1),
        axum::body::to_bytes(req.into_body(), MAX_BODY),
    )
    .await
    {
        Ok(Ok(body)) => body,
        _ => {
            return locked_response(
                StatusCode::BAD_REQUEST,
                "Invalid diagnostic telemetry request.",
            );
        }
    };
    let Ok(input) = serde_json::from_slice::<Input>(&body) else {
        return locked_response(
            StatusCode::BAD_REQUEST,
            "Diagnostic telemetry enabled must be a boolean.",
        );
    };
    let Ok(permit) = store.sample.clone().try_acquire_owned() else {
        return unavailable();
    };
    let app = app.clone();
    let store = store.clone();
    let published = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&published);
    let job = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let owner_check = || {
            current(&app, &store.owner, &nonce, true)
                .then_some(())
                .ok_or_else(|| io::Error::from(io::ErrorKind::PermissionDenied))
        };
        store
            .layout
            .save_diagnostic_preference(input.diagnostics_enabled, owner_check, || {
                observed.store(true, Ordering::Release);
            })
    });
    match job.await {
        Ok(Ok(preference)) => reply(preference),
        _ if published.load(Ordering::Acquire) => unconfirmed(),
        Ok(Err(error)) if error.kind() == io::ErrorKind::PermissionDenied => refused(),
        _ => unavailable(),
    }
}
