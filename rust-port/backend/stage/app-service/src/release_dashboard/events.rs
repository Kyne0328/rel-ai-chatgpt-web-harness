//! Bounded live revisions for the owner-authenticated released Dashboard.
//! The outer service owns authorization and shutdown. This does not read
//! runtime logs, contact MCP clients, start processes or open new paths.
use super::overview::{Overview, WorkspaceMetadataProjection, WorkspaceProbe};
use axum::{
    http::{HeaderValue, StatusCode, header},
    response::{
        IntoResponse, Response,
        sse::{Event, Sse},
    },
};
use futures_util::stream;
use relai_rust::dashboard_history::DashboardHistory;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    convert::Infallible,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, broadcast, watch},
    task::JoinHandle,
    time::{Instant, Interval, MissedTickBehavior, interval_at, sleep_until},
};

const CLIENTS: usize = 8;
const BACKLOG_FRAMES: usize = 16;
const MAX_DATA: usize = 64 * 1024 - 256; // Leave room for the SSE envelope/ID.
const SAMPLE_PERIOD: Duration = Duration::from_secs(1);
const HEARTBEAT: Duration = Duration::from_secs(15);
const AUTHORIZED_STREAM_LIMIT: Duration = Duration::from_secs(12 * 60 * 60);

pub(super) struct Events {
    overview: Arc<Overview>,
    history: Option<DashboardHistory>,
    stream_id: String,
    state: Mutex<Observed>,
    sender: broadcast::Sender<Event>,
    shutdown: watch::Sender<bool>,
    workspace_snapshot_changed: watch::Sender<()>,
    sampler: Mutex<Option<JoinHandle<()>>>,
    slots: Arc<Semaphore>,
}

struct Observed {
    workspace: BTreeMap<String, WorkspaceProbe>,
    history_closed: bool,
    workspace_revision: u64,
    connection_revision: u64,
    local_read_verified: Option<bool>,
    task_revision: u64,
    sequence: u64,
}

impl Observed {
    fn revisions(&self) -> Value {
        json!({
            "task":self.task_revision,"connection":self.connection_revision,"workspace":self.workspace_revision,
            "process":0,"diagnostics":0,
        })
    }
}

struct Client {
    ready: Option<Event>,
    updates: broadcast::Receiver<Event>,
    shutdown: watch::Receiver<bool>,
    workspace_snapshot_changed: watch::Receiver<()>,
    heartbeat: Interval,
    deadline: Instant,
    _slot: OwnedSemaphorePermit,
}

impl Events {
    /// Both IDs come from the trusted startup path, independent of authorization
    /// secrets. The released aggregate snapshot and live IDs are distinct.
    pub(super) fn new(
        overview: Arc<Overview>,
        history: Option<DashboardHistory>,
        stream_id: String,
    ) -> Arc<Self> {
        let observed = Observed {
            workspace: overview.probe_workspace_states(),
            history_closed: history.as_ref().is_some_and(DashboardHistory::still_closed),
            workspace_revision: 0,
            connection_revision: 0,
            local_read_verified: overview.local_read_verified(),
            task_revision: 0,
            sequence: 0,
        };
        let (sender, _) = broadcast::channel(BACKLOG_FRAMES);
        let (shutdown, stop) = watch::channel(false);
        let (workspace_snapshot_changed, _) = watch::channel(());
        let events = Arc::new(Self {
            overview,
            history,
            stream_id,
            state: Mutex::new(observed),
            sender,
            shutdown,
            workspace_snapshot_changed,
            sampler: Mutex::new(None),
            slots: Arc::new(Semaphore::new(CLIENTS)),
        });
        let weak = Arc::downgrade(&events);
        let sampler = tokio::spawn(async move {
            let mut stop = stop;
            let mut ticks = ticker(SAMPLE_PERIOD);
            loop {
                tokio::select! {
                    biased;
                    _ = stop.changed() => break,
                    _ = ticks.tick() => {
                        let Some(events) = weak.upgrade() else { break };
                        // Do not observe any workspace or History when idle.
                        if events.sender.receiver_count() != 0
                            && let Ok(mut state) = events.state.lock()
                        {
                            events.observe(&mut state);
                        }
                    }
                }
            }
        });
        *events.sampler.lock().expect("new sampler mutex") = Some(sampler);
        events
    }

    // The caller has already authenticated. Reuse only the pinned setup reader;
    // bounded blocking I/O never occupies a runtime worker or an event lock.
    #[cfg(target_os = "linux")]
    pub(super) async fn setup_status(&self) -> Option<Value> {
        static READS: Semaphore = Semaphore::const_new(4);
        let permit = READS.try_acquire().ok()?;
        let overview = Arc::clone(&self.overview);
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            overview.setup_status()
        }).await.ok()?
    }

    #[cfg(target_os = "linux")]
    pub(super) fn has_configured_project_source(&self, path: &str) -> bool {
        self.overview.has_configured_project_source(path)
    }

    // Observe only already-admitted aliases and their current sampled flags.
    // In particular, this never refreshes the observer or returns a path.
    pub(super) fn diagnostic_workspaces(&self, alias: &str) -> BTreeMap<String, bool> {
        let Ok(state) = self.state.lock() else {
            return BTreeMap::new();
        };
        if !alias.is_empty() {
            return state.workspace.get(alias)
                .map(|probe| (alias.to_owned(), probe.folder_available()))
                .into_iter()
                .collect();
        }
        state.workspace.iter()
            .filter(|(alias, _)| super::diagnostics::valid_alias(alias))
            .take(super::diagnostics::MAX_ALIASES + 1)
            .map(|(alias, probe)| (alias.clone(), probe.folder_available()))
            .collect()
    }

    pub(super) fn snapshot(&self, query: Option<&str>) -> Value {
        let Ok(mut state) = self.state.lock() else {
            return json!({"ok":false,"error":"Dashboard state unavailable."});
        };
        self.observe(&mut state);
        // Reuse the exact observed workspace base for both the HTTP payload and
        // its live revisions. Legitimate History remains an immutable source.
        let mut snapshot = self
            .overview
            .snapshot(self.history.as_ref(), query, &state.workspace, state.local_read_verified);
        self.observe_history(&mut state);
        snapshot["live"] = self.live(&state);
        snapshot
    }

    pub(super) fn record_workspace_metadata(
        &self,
        metadata: &relai_rust::normal_config::dashboard_workspace::DashboardWorkspaceMetadata,
    ) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        match self.overview.apply_workspace_metadata(metadata) {
            WorkspaceMetadataProjection::Unverified => return false,
            WorkspaceMetadataProjection::AlreadyCurrent => {
                return state.workspace.contains_key(&metadata.alias);
            }
            WorkspaceMetadataProjection::Changed => (),
        }
        self.invalidate_workspace_snapshot();
        self.observe(&mut state);
        if let Some(workspace) = state.workspace.get(&metadata.alias) {
            let operational = workspace.operational();
            self.send_workspace_event(&mut state, &metadata.alias, operational);
            true
        } else {
            false
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn record_workspace_creation(
        &self,
        saved: &relai_rust::normal_config::dashboard_workspace::DashboardWorkspaceSaved,
    ) -> bool {
        let Ok(mut state) = self.state.lock() else {return false;};
        if !self.overview.apply_created_workspace(saved) {return false;}
        self.invalidate_workspace_snapshot();
        // The existing observer advances the workspace revision exactly once
        // for the added alias. Reconnecting clients see it in ready.
        self.observe(&mut state);
        state.workspace.contains_key(&saved.workspace().alias)
    }

    fn invalidate_workspace_snapshot(&self) {
        // Called under the observation lock before publishing the new
        // revision. The released reducer merges existing operational rows but
        // not catalog metadata or aggregate health rows/findings.
        // Retire old streams before they can consume the changed revision as
        // a delta; the unmodified client reconnects and catches up from ready.
        self.workspace_snapshot_changed.send_replace(());
    }

    pub(super) fn open(&self) -> Response {
        let Ok(slot) = self.slots.clone().try_acquire_owned() else {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                "Dashboard event stream unavailable.",
            )
                .into_response();
        };
        let Ok(mut state) = self.state.lock() else {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        };
        self.observe(&mut state);
        // Subscribe after sampling, before releasing the lock. A transition is
        // either included in ready or delivered afterward, never lost between.
        let updates = self.sender.subscribe();
        let workspace_snapshot_changed = self.workspace_snapshot_changed.subscribe();
        let mut ready = self.live(&state);
        ready["ok"] = true.into();
        ready["generatedAt"] = super::overview::utc_now().into();
        drop(state);

        let client = Client {
            ready: Some(Event::default().event("ready").data(ready.to_string())),
            updates,
            shutdown: self.shutdown.subscribe(),
            workspace_snapshot_changed,
            heartbeat: ticker(HEARTBEAT),
            deadline: Instant::now() + AUTHORIZED_STREAM_LIMIT,
            _slot: slot,
        };
        let mut response = Sse::new(stream::unfold(client, Client::next)).into_response();
        let headers = response.headers_mut();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/event-stream; charset=utf-8"),
        );
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache, no-transform"),
        );
        headers.insert(header::CONNECTION, HeaderValue::from_static("keep-alive"));
        headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
        response
    }

    pub(super) async fn close(&self) {
        // Managed shutdown must wake streaming response bodies before Axum
        // starts waiting for graceful connection completion.
        self.slots.close();
        self.shutdown.send_replace(true);
        let sampler = self.sampler.lock().ok().and_then(|mut slot| slot.take());
        if let Some(sampler) = sampler {
            let _ = sampler.await;
        }
    }

    fn live(&self, state: &Observed) -> Value {
        json!({"streamId":self.stream_id,"revisions":state.revisions()})
    }

    fn observe(&self, state: &mut Observed) {
        let next = self.overview.probe_workspace_states();
        if next.iter().any(|(alias, current)| {
            state.workspace.get(alias)
                .is_some_and(|previous| !previous.same_health_status(current))
        }) {
            self.invalidate_workspace_snapshot();
        }
        for (alias, workspace) in &next {
            if state.workspace.get(alias).is_some_and(|previous| {
                previous.same_availability(workspace) && previous.same_health_status(workspace)
            }) {
                continue;
            }
            self.send_workspace_event(state, alias, workspace.operational());
        }
        state.workspace = next;
        let observation = self.overview.local_read_verified();
        if state.local_read_verified != observation {
            state.local_read_verified = observation;
            state.connection_revision += 1;
            state.sequence += 1;
            let data = json!({
                "ok":true,"streamId":self.stream_id,"sequence":state.sequence,
                "domain":"connection","revision":state.connection_revision,
                "generatedAt":super::overview::utc_now(),
                "connection":self.overview.public_connection_view(observation)
            }).to_string();
            let _ = self.sender.send(if data.len() <= MAX_DATA {
                Event::default()
                    .id(format!("{}:{}", self.stream_id, state.sequence))
                    .event("connection.updated").data(data)
            } else {
                stream_error("The connection update is too large to send.")
            });
        }
        self.observe_history(state);
    }

    fn send_workspace_event(&self, state: &mut Observed, alias: &str, operational: Value) {
        state.workspace_revision += 1;
        state.sequence += 1;
        let data = json!({
            "ok":true,"streamId":self.stream_id,"sequence":state.sequence,
            "domain":"workspace","revision":state.workspace_revision,
            "generatedAt":super::overview::utc_now(),"alias":alias,"state":operational
        })
        .to_string();
        let _ = self.sender.send(if data.len() <= MAX_DATA {
            Event::default()
                .id(format!("{}:{}", self.stream_id, state.sequence))
                .event("workspace.updated")
                .data(data)
        } else {
            stream_error("The workspace update is too large to send.")
        });
    }

    fn observe_history(&self, state: &mut Observed) {
        let closed = self
            .history
            .as_ref()
            .is_some_and(DashboardHistory::still_closed);
        if state.history_closed != closed {
            state.history_closed = closed;
            // There is no live task provider for a sealed capture. Trigger the
            // released authoritative refresh, not a made-up task/activity event.
            state.task_revision += 1;
            let _ = self.sender.send(stream_error(
                "Persisted Dashboard history availability changed. Refresh the Dashboard.",
            ));
        }
    }
}

impl Client {
    async fn next(mut self) -> Option<(Result<Event, Infallible>, Self)> {
        if *self.shutdown.borrow() || self.workspace_snapshot_changed.has_changed().unwrap_or(true) {
            return None;
        }
        let event = if let Some(ready) = self.ready.take() {
            ready
        } else {
            tokio::select! {
                biased;
                _ = self.shutdown.changed() => return None,
                _ = self.workspace_snapshot_changed.changed() => return None,
                _ = sleep_until(self.deadline) => return None,
                // Lag disconnects this client instead of silently advancing the
                // browser store behind the server's authoritative revision.
                item = self.updates.recv() => item.ok()?,
                _ = self.heartbeat.tick() => {
                    let ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
                    Event::default().comment(format!("keepalive {ms}"))
                }
            }
        };
        // Do not hand a queued data frame to a stream retired while waiting.
        if self.workspace_snapshot_changed.has_changed().unwrap_or(true) {
            return None;
        }
        Some((Ok(event), self))
    }
}

fn ticker(period: Duration) -> Interval {
    let mut ticker = interval_at(Instant::now() + period, period);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
    ticker
}

fn stream_error(message: &str) -> Event {
    Event::default().event("dashboard.error").data(
        json!({
            "ok":false,"errorCode":"unknown","error":message,"title":"Something went wrong",
            "recovery":{
                "message":"Try the action again. Open Troubleshooting if the problem continues.",
                "actionLabel":"Troubleshoot","href":"#diagnostics","retryable":true,
            }
        })
        .to_string(),
    )
}
