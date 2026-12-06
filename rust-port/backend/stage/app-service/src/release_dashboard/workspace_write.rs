//! Owner-authenticated, metadata-only workspace save. The service never takes
//! a grant from request JSON and never accepts a destructive operation.
use super::{Dashboard, auth_failure, authorize, events::Events, header_one, locked_response};
use axum::{
    Json,
    extract::Request,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use relai_rust::normal_config::{
    ConfigLocation,
    dashboard_workspace::{
        DashboardWorkspaceUpsert, MAX_WORKSPACE_UPSERT_BODY, WorkspaceUpsertErrorKind,
    },
};
#[cfg(target_os = "linux")]
use relai_rust::normal_config::dashboard_workspace::{DashboardWorkspaceError, DashboardWorkspaceSaved};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::Semaphore;

#[derive(Clone)]
pub(super) struct WorkspaceWrites {
    location: Arc<ConfigLocation>,
    slot: Arc<Semaphore>,
}

impl WorkspaceWrites {
    pub(super) fn new(location: ConfigLocation) -> Self {
        Self {
            location: Arc::new(location),
            slot: Arc::new(Semaphore::new(1)),
        }
    }
}

pub(super) async fn upsert(app: &Dashboard, req: Request) -> Response {
    if authorize(app, &req, false).is_none() {
        return auth_failure();
    }
    if header_one(req.headers(), "origin") != Some(&app.origin) || req.uri().query().is_some() {
        return locked_response(
            StatusCode::FORBIDDEN,
            "Same-origin Dashboard write required.",
        );
    }
    let Some(writes) = &app.workspace_writes else {
        return locked_response(
            StatusCode::FORBIDDEN,
            "Workspace metadata updates are not enabled on this listener.",
        );
    };
    if header_one(req.headers(), "content-type")
        .and_then(|s| s.split(';').next())
        .is_none_or(|v| !v.trim().eq_ignore_ascii_case("application/json"))
    {
        return locked_response(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Expected application/json.",
        );
    }
    let Ok(permit) = writes.slot.clone().try_acquire_owned() else {
        return response_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "A workspace metadata update is already in progress.",
        );
    };
    let bytes = match tokio::time::timeout(
        std::time::Duration::from_secs(5),
        axum::body::to_bytes(req.into_body(), MAX_WORKSPACE_UPSERT_BODY),
    )
    .await
    {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(_)) => {
            return locked_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Workspace request is too large.",
            );
        }
        Err(_) => {
            return locked_response(
                StatusCode::REQUEST_TIMEOUT,
                "Workspace request took too long.",
            );
        }
    };
    let request = match DashboardWorkspaceUpsert::parse(&bytes) {
        Ok(request) => request,
        Err(error) => return response_error(StatusCode::BAD_REQUEST, &error.to_string()),
    };
    let location = Arc::clone(&writes.location);
    let events: Option<Arc<Events>> = app.events.clone();
    let published = Arc::new(AtomicBool::new(false));
    let watched = Arc::clone(&published);
    // Keep the commit and the corresponding in-memory projection ordered,
    // even if the client disconnects while a validated operation settles.
    let operation = tokio::spawn(async move {
        let _permit = permit;
        let primary = Arc::clone(&watched);
        let saved = tokio::task::spawn_blocking(move || {
            location.dashboard_workspace_upsert_observing_primary(&request, || {
                primary.store(true, Ordering::Release);
            })
        })
        .await;
        match saved {
            Ok(Ok(saved))
                if events.is_some_and(|state| state.record_workspace_metadata(saved.workspace())) =>
            {
                Json(saved.to_json()).into_response()
            }
            Ok(Ok(_)) => unconfirmed(),
            Ok(Err(_)) | Err(_) if watched.load(Ordering::Acquire) => unconfirmed(),
            Ok(Err(error)) => {
                let status = match error.kind {
                    WorkspaceUpsertErrorKind::Invalid => StatusCode::BAD_REQUEST,
                    WorkspaceUpsertErrorKind::Conflict => StatusCode::CONFLICT,
                    WorkspaceUpsertErrorKind::Scope => StatusCode::FORBIDDEN,
                    WorkspaceUpsertErrorKind::Busy | WorkspaceUpsertErrorKind::Storage => {
                        StatusCode::SERVICE_UNAVAILABLE
                    }
                };
                response_error(status, &error.to_string())
            }
            Err(_) => response_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Workspace metadata update could not be confirmed.",
            ),
        }
    });
    operation.await.unwrap_or_else(|_| {
        if published.load(Ordering::Acquire) {
            unconfirmed()
        } else {
            response_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Workspace metadata update could not be confirmed.",
            )
        }
    })
}

fn unconfirmed() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({
            "ok": false,
            "outcomeUnknown": true,
            "errorCode": "dashboard_action_unconfirmed",
            "error": "No confirmation received. The action may have completed. Check the refreshed state before trying again."
        })),
    ).into_response()
}

fn response_error(status: StatusCode, message: &str) -> Response {
    (
        status,
        Json(json!({"ok":false,"errorCode":"workspace_unavailable","error":message})),
    )
        .into_response()
}

#[cfg(target_os = "linux")]
#[allow(dead_code)]
#[derive(Clone, Copy)]
pub(super) enum NativeCreateResult {
    Saved,
    Busy,
    Invalid,
    Conflict,
    ChoiceLost,
    Storage,
    Unknown,
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy)]
enum PrimaryReceipt {
    BeforeAttempt,
    Attempted,
    Published,
}

#[cfg(target_os = "linux")]
#[allow(dead_code)]
impl NativeCreateResult {
    fn settled(
        result: Result<DashboardWorkspaceSaved, DashboardWorkspaceError>,
        proof: PrimaryReceipt,
        events: Option<&Events>,
    ) -> Self {
        use NativeCreateResult::*;
        match result {
            Ok(saved) if matches!(proof, PrimaryReceipt::Published)
                && events.is_some_and(|state| state.record_workspace_creation(&saved)) => Saved,
            Ok(_) => Unknown, // Missing independent projection is not Saved.
            Err(_) if !matches!(proof, PrimaryReceipt::BeforeAttempt) => Unknown,
            Err(error) => match error.kind {
                WorkspaceUpsertErrorKind::Invalid => Invalid,
                WorkspaceUpsertErrorKind::Conflict => Conflict,
                WorkspaceUpsertErrorKind::Scope => ChoiceLost,
                WorkspaceUpsertErrorKind::Busy => Busy,
                WorkspaceUpsertErrorKind::Storage => Storage,
            },
        }
    }
    pub(super) fn reply(self) -> serde_json::Value {
        use NativeCreateResult::*;
        // Error prose is intentionally fixed: a lower-level error may name a
        // path, configuration value, or private location.
        match self {
            Saved => json!({"ok":true}),
            Unknown => json!({"ok":false,"outcomeUnknown":true,"error":"The project save could not be confirmed."}),
            err => json!({"ok":false,"error":match err {
                Busy => "A workspace metadata update is already in progress.",
                Invalid => "The project name or selected source is not valid.",
                Conflict => "That project name or source folder is already in use.",
                ChoiceLost => "Choose the project folder again before saving.",
                Storage => "The project could not be saved to the local configuration.",
                Saved | Unknown => unreachable!(),
            }}),
        }
    }
}

#[cfg(target_os = "linux")]
#[allow(dead_code)]
pub(super) enum StartNativeCreate {
    Busy,
    Running(tokio::sync::oneshot::Receiver<NativeCreateResult>),
}

#[cfg(target_os = "linux")]
#[allow(dead_code)]
impl WorkspaceWrites {
    /// Starts only a concrete one-use typed Create from the private owner.
    /// Use the exact same ordinary Save semaphore and event projection. A
    /// disconnected caller must never cause an automatic duplicate write.
    pub(super) fn start_native_create(
        &self,
        operation: super::native_browse_dispatch::NativeCreate,
        events: Option<Arc<Events>>,
        owner_still_current: super::browse_bootstrap::PeerLease,
    ) -> StartNativeCreate {
        let Ok(permit) = self.slot.clone().try_acquire_owned() else {
            return StartNativeCreate::Busy;
        };
        let location=Arc::clone(&self.location);
        let (send,receive)=tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let _permit=permit;
            let saved=tokio::task::spawn_blocking(move||{
                // Fail before any filesystem changes when the private owner
                // is already retired before this queued operation begins.
                if !owner_still_current.live() {return None;}
                let proof=std::cell::Cell::new(PrimaryReceipt::BeforeAttempt);
                let result=operation.persist_while(
                    &location, || owner_still_current.live(),
                    || proof.set(PrimaryReceipt::Attempted), || proof.set(PrimaryReceipt::Published),
                );
                Some((result, proof.get()))
            }).await;
            let outcome=match saved {
                Ok(Some((result, proof)))=>NativeCreateResult::settled(result, proof, events.as_deref()),
                Ok(None)=>NativeCreateResult::ChoiceLost,
                Err(_)=>NativeCreateResult::Unknown,
            };
            let _=send.send(outcome);
        });
        StartNativeCreate::Running(receive)
    }
}

#[cfg(target_os = "linux")]
#[allow(dead_code)]
#[path = "modal_write_scope.rs"]
mod modal_write_scope;

#[cfg(target_os = "linux")]
#[allow(unused_imports)]
pub(super) use modal_write_scope::{
    NativeWriteDrain, NativeWriteJob, NativeWritePoll, OwnedModalWrite, ScopedNativeCreate,
};

