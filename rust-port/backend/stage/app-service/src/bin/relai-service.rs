#![recursion_limit = "256"]
//! Normal Rel.AI product service, starting with the released Dashboard entry point.
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    fs,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddrV4},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::net::TcpListener;

#[cfg(target_os = "linux")]
#[path = "../release_dashboard/stdio.rs"]
mod stdio;

// The exact typed protocol remains unused by the dormant ownership stage.
// No Dashboard state or request handler holds this capability.
#[cfg(target_os = "linux")]
#[allow(dead_code)]
#[path = "../release_dashboard/folder_picker_adopt.rs"]
mod folder_picker_adopt;
#[cfg(target_os = "linux")]
#[allow(dead_code)]
#[path = "../release_dashboard/folder_picker_channel.rs"]
mod folder_picker_channel;
#[cfg(target_os = "linux")]
#[path = "../release_dashboard/folder_picker_lifetime.rs"]
mod folder_picker_lifetime;
#[cfg(target_os = "linux")]
#[path = "../release_dashboard/owned_storage.rs"]
mod owned_storage;
#[cfg(target_os = "linux")]
#[path = "../release_dashboard/managed_analytics.rs"]
mod managed_analytics;
#[cfg(target_os = "linux")]
#[path = "../release_dashboard/installed_extensions_view.rs"]
#[allow(dead_code)]
mod installed_extensions_view;
#[cfg(target_os = "linux")]
#[path = "../release_dashboard/browse_bootstrap.rs"]
mod browse_bootstrap;
#[cfg(target_os = "linux")]
#[path = "../release_dashboard/browse_commit_wire.rs"]
mod browse_commit_wire;
#[cfg(target_os = "linux")]
#[path = "../release_dashboard/local_listener_view.rs"]
mod local_listener_view;
#[cfg(target_os = "linux")]
#[allow(dead_code)]
#[path = "../release_dashboard/arm.rs"]
mod arm;
#[cfg(target_os = "linux")]
#[allow(dead_code)]
#[path = "../release_dashboard/folder_add_intent.rs"]
mod folder_add_intent;
#[cfg(target_os = "linux")]
#[allow(dead_code)]
#[path = "../release_dashboard/folder_approval.rs"]
mod folder_approval;
#[cfg(target_os = "linux")]
#[allow(dead_code)]
#[path = "../release_dashboard/folder_selection_pin.rs"]
mod folder_selection_pin;
#[cfg(target_os = "linux")]
#[allow(dead_code)]
#[path = "../release_dashboard/native_browse_dispatch.rs"]
mod native_browse_dispatch;
#[cfg(target_os = "linux")]
#[allow(dead_code)]
#[path = "../release_dashboard/native_ui_wire.rs"]
mod native_ui_wire;
#[cfg(target_os = "linux")]
#[allow(dead_code)]
#[path = "../release_dashboard/picker_owner.rs"]
mod picker_owner;
#[cfg(target_os = "linux")]
#[path = "../release_dashboard/owned_browse_loop.rs"]
mod owned_browse_loop;
#[cfg(target_os = "linux")]
#[path = "../release_dashboard/rfm1.rs"]
#[allow(dead_code)] // host half shares the adapter source
mod rfm1;
#[cfg(target_os = "linux")]
#[path = "../release_dashboard/rotating_browse.rs"]
mod rotating_browse;

#[cfg(target_os = "linux")]
#[path = "../release_dashboard/project_preflight.rs"]
mod project_preflight;

#[cfg(unix)]
#[path = "../release_dashboard/build_identity.rs"]
mod build_identity;
#[cfg(unix)]
#[path = "../release_dashboard/offline_service_cli.rs"]
mod offline_service_cli;

#[cfg(unix)]
#[path = "../release_dashboard/overview.rs"]
mod overview;

#[cfg(target_os = "linux")]
#[path = "../release_dashboard/setup_status.rs"]
mod setup_status;
#[cfg(target_os="linux")]
#[path = "../release_dashboard/owned_setup.rs"]
mod owned_setup;

#[cfg(unix)]
#[path = "../release_dashboard/home_latest_tasks.rs"]
mod home_latest_tasks;

#[cfg(unix)]
#[path = "../release_dashboard/project_last_checks.rs"]
mod project_last_checks;

#[path = "../release_dashboard/health.rs"]
mod health;

#[cfg(target_os = "linux")]
#[path = "../release_dashboard/diagnostic_preference.rs"]
mod diagnostic_preference;

#[cfg(target_os = "linux")]
#[path = "../release_dashboard/host_memory.rs"]
mod host_memory;

#[cfg(unix)]
#[path = "../release_dashboard/diagnostics.rs"]
mod diagnostics;
#[cfg(target_os = "linux")]
#[path = "../release_dashboard/diagnostics_export.rs"]
mod diagnostics_export;

#[cfg(unix)]
#[path = "../release_dashboard/events.rs"]
mod events;

#[cfg(unix)]
#[path = "../release_dashboard/workspace_write.rs"]
mod workspace_write;

#[path = "../release_dashboard/release_notes.rs"]
mod release_notes;

#[path = "../release_dashboard/managed_parent_end.rs"]
mod managed_parent_end;
use managed_parent_end::ParentEnd;

const SHELL: &str = include_str!("../release_dashboard/shell.html");
#[cfg(target_os = "linux")]
#[path = "../release_dashboard/monaco_vendor.rs"]
mod monaco_vendor;

#[path = "../release_dashboard/frontend_asset_catalog.rs"]
mod frontend_asset_catalog;
use frontend_asset_catalog::{
    HOME_LATEST_TASKS_PRESENTATION, PROJECT_LAST_CHECKS_PRESENTATION,
    RETAINED_VALIDATION_NOTICE_PRESENTATION,
};

const COOKIE: &str = "relai_dashboard_session";
const BOOTSTRAP_LIFETIME: Duration = Duration::from_secs(60);
const SESSION_LIFETIME: Duration = Duration::from_secs(12 * 60 * 60);

#[derive(Clone)]
struct Dashboard {
    host: String,
    origin: String,
    assets: Arc<ReleaseAssets>,
    #[cfg(target_os = "linux")]
    monaco: Option<MonacoMount>,
    health: health::LocalHealth,
    tool_catalog: Vec<serde_json::Value>,
    #[cfg(target_os = "linux")]
    local_read_evidence: Option<relai_rust::http::LocalReadEvidence>,
    #[cfg(unix)]
    diagnostics: diagnostics::Diagnostics,
    #[cfg(target_os = "linux")]
    repository_lane: Option<relai_rust::repository_lane::RepositoryLane>,
    #[cfg(target_os = "linux")]
    resource_memory: host_memory::HostMemory,
    state_dir_label: Option<PathBuf>,
    session: Arc<Mutex<Session>>,
    #[cfg(unix)]
    history: Option<relai_rust::dashboard_history::DashboardHistory>,
    #[cfg(unix)]
    retained_validation_notice: bool,
    #[cfg(unix)]
    task_files: Option<relai_rust::dashboard_history::DashboardTaskFiles>,
    #[cfg(target_os = "linux")]
    committed_diff: Option<relai_rust::dashboard_history::DashboardCommittedDiff>,
    #[cfg(unix)]
    retained_goal: Option<relai_rust::dashboard_history::DashboardRetainedGoal>,
    #[cfg(unix)]
    events: Option<Arc<events::Events>>,
    #[cfg(unix)]
    workspace_writes: Option<workspace_write::WorkspaceWrites>,
    #[cfg(target_os = "linux")]
    dashboard_work: Option<relai_work::session::DashboardWorkReader>,
    #[cfg(target_os="linux")]
    owned_setup: Option<Arc<owned_setup::Store>>,
    #[cfg(target_os = "linux")]
    diagnostic_preference: Option<diagnostic_preference::Store>,
    #[cfg(target_os="linux")]
    installed_extensions: Option<(Arc<installed_extensions_view::OwnedRead>,browse_bootstrap::PeerLease)>,
}

struct Session {
    bootstrap: Option<([u8; 32], Instant)>,
    cookie: Option<([u8; 32], Instant)>,
    #[cfg(target_os = "linux")]
    native_anchor: Option<browse_bootstrap::BootstrapAnchor>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    // A standalone information request is not a service launch. Return
    // before the managed-FD tail, the runtime, config and asset selection.
    #[cfg(unix)]
    if offline_service_cli::help_requested(&args) {
        return offline_service_cli::print_help(&mut std::io::stdout().lock()).map_err(Into::into);
    }
    #[cfg(target_os = "linux")]
    // SAFETY: this is the fresh exec entry before the Tokio macro, any
    // service workers, or another owner of the explicit managed pair.
    let (args, picker, storage_peer, analytics_peer) = unsafe { folder_picker_lifetime::take_managed_tail(args)? };
    #[cfg(target_os = "linux")]
    if let [mode, opt_in] = args.as_slice()
        && mode == "--stdio"
        && opt_in == "--owned-exact-edit"
        && picker.is_none()
        && storage_peer.is_none()
        && analytics_peer.is_none()
    {
        // SAFETY: exact explicit private-launch mode, fresh service before
        // any Tokio/runtime worker. FD 3 is owner socket, FD 4 owned root, and FD 5 receipt-sibling dir.
        return unsafe { relai_rust::owned_edit_stdio::run_inherited() }.map_err(Into::into);
    }
    #[cfg(target_os = "linux")]
    if let [mode, opt_in] = args.as_slice()
        && mode == "--stdio"
        && opt_in == "--owned-exact-diff"
        && picker.is_none()
        && storage_peer.is_none()
        && analytics_peer.is_none()
    {
        // SAFETY: exact review-only private startup; fresh owner socket/root FDs.
        return unsafe { relai_rust::owned_review_stdio::run_local_review() }.map_err(Into::into);
    }
    #[cfg(target_os = "linux")]
    if let [mode, opt_in] = args.as_slice()
        && mode == "--stdio"
        && opt_in == "--owned-index-restore"
        && picker.is_none()
        && storage_peer.is_none()
        && analytics_peer.is_none()
    {
        // SAFETY: exact restore-only private startup; fresh owner socket/root FDs.
        return unsafe { relai_rust::owned_index_restore_stdio::run_local_index_restore() }.map_err(Into::into);
    }
    #[cfg(target_os = "linux")]
    if let [mode, opt_in] = args.as_slice()
        && mode == "--stdio"
        && opt_in == "--owned-review-replay"
        && picker.is_none()
        && storage_peer.is_none()
        && analytics_peer.is_none()
    {
        // SAFETY: fresh exact replay-only opt-in; exclusive fixed owner,
        // workspace, checkpoint directory and historical record descriptors.
        return unsafe { relai_rust::owned_review_replay_stdio::run_inherited() }
            .map_err(Into::into);
    }
    // Explicit stdio is synchronous and must not initialize an HTTP I/O driver.
    #[cfg(target_os = "linux")]
    if let [mode, key, config, flags @ ..] = args.as_slice()
        && mode == "--stdio"
        && key == "--config"
    {
        let (work, extra) = relai_mcp::work::take_work_flags(flags)?;
        if !extra.is_empty() {
            return Err("Unexpected stdio startup arguments.".into());
        }
        return stdio::run(Path::new(config), work);
    }
    run_service(
        args,
        #[cfg(target_os = "linux")]
        picker,
        #[cfg(target_os = "linux")]
        storage_peer,
        #[cfg(target_os = "linux")]
        analytics_peer,
    )
}

#[tokio::main(flavor = "current_thread")]
async fn run_service(
    args: Vec<OsString>,
    #[cfg(target_os = "linux")] picker: Option<folder_picker_lifetime::DormantPicker>,
    #[cfg(target_os = "linux")] storage_peer: Option<owned_storage::Peer>,
    #[cfg(target_os = "linux")] analytics_peer: Option<managed_analytics::Peer>,
) -> Result<(), Box<dyn std::error::Error>> {
    let args = args.as_slice();
    let (public, port) = match args {
        [key, dir, port_key, value, ..] if key == "--public" && port_key == "--port" => (
            PathBuf::from(dir),
            value.to_str().ok_or("Invalid port")?.parse()?,
        ),
        _ => {
            return Err(
                "Usage: relai-service --public <absolute release assets dir> --port <port>".into(),
            );
        }
    };
    let mut rest = &args[4..];
    let managed = matches!(rest, [mode, ..] if mode == "--managed");
    if managed {
        rest = &rest[1..];
    }
    let frontend_selection = rest
        .first()
        .and_then(|mode| frontend_asset_catalog::explicit_flag(mode));
    if frontend_selection.is_some() {
        rest = &rest[1..];
    }
    #[cfg(target_os = "linux")]
    let mcp = if let [mode, config, tail @ ..] = rest
        && mode == "--mcp-config"
    {
        rest = tail;
        let token = env::var("REL_AI_MCP_TOKEN")
            .map_err(|_| "Local MCP requires an owner-provided REL_AI_MCP_TOKEN.")?;
        Some((stdio::load_config_and_read_grant(Path::new(config))?, token))
    } else {
        None
    };
    #[cfg(target_os = "linux")]
    let work = {
        let (selection, extra) = relai_mcp::work::take_work_flags(rest)?;
        rest = extra;
        if let Some((source, destination)) = selection {
            let (_, mcp_token) = mcp
                .as_ref()
                .ok_or("Work requires an explicit local MCP listener.")?;
            let credential = env::var("REL_AI_MCP_WORK_TOKEN")
                .map_err(|_| "Work requires an independent owner-provided bearer.")?;
            let valid =
                |s: &str| (32..=256).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_graphic());
            if !valid(mcp_token) || !valid(&credential) || mcp_token == &credential {
                return Err(
                    "Work authorization must be independent from file and MCP authorization."
                        .into(),
                );
            }
            let copy = relai_work::session::OwnedWorkCopy::create_from_closed(
                source,
                destination,
            )
            .map_err(|fault| fault.code())?;
            Some(
                relai_work::session::LoopbackWork::attach(
                    &copy,
                    &credential,
                    Some(mcp_token),
                    Some(mcp_token),
                )
                .map_err(|fault| fault.code())?,
            )
        } else {
            None
        }
    };
    #[cfg(unix)]
    let (history, retained_goal) = {
        let mut goal_dir = None;
        if let [remaining @ .., flag, directory] = rest
            && flag == "--closed-goal-state-dir"
        {
            rest = remaining;
            goal_dir = Some(Path::new(directory));
        }
        let history_dir = match rest {
            [] => None,
            [flag, dir] if flag == "--closed-state-dir" => {
                let path = Path::new(dir);
                if !path.is_absolute() {
                    return Err("The closed state directory must be absolute".into());
                }
                Some(path)
            }
            _ => return Err("Unexpected service arguments.".into()),
        };
        let goal = retained_goal_selection(goal_dir, history_dir)?;
        let history = history_dir
            .map(relai_rust::dashboard_history::DashboardHistory::open_closed_state_dir)
            .transpose()?;
        (history, goal)
    };
    #[cfg(target_os = "linux")]
    let mut history = history;
    #[cfg(all(windows, feature = "windows-native-mcp-discovery"))]
    let windows_mcp = match rest {
        [flag, config] if managed && flag == "--mcp-config" => {
            let token = windows_discovery_token(Path::new(config))?;
            rest = &[];
            Some(token)
        }
        _ => None,
    };
    #[cfg(not(unix))]
    if !rest.is_empty() {
        return Err("Unexpected service arguments.".into());
    }
    #[cfg(target_os = "linux")]
    let committed_selection = committed_diff_selection(
        history.as_ref(), managed && mcp.is_none() && retained_goal.is_none(),
    )?;
    #[cfg(target_os = "linux")]
    let task_files = if committed_selection.is_none() {task_files_selection(history.as_ref())?} else {None};
    #[cfg(target_os = "linux")]
    let mut committed_diff=None;
    #[cfg(target_os = "linux")]
    let cold_overview_role = managed && mcp.is_none() && work.is_none()
        && frontend_selection.is_none() && retained_goal.is_none() && task_files.is_none()
        && committed_selection.is_none();
    #[cfg(all(unix, not(target_os = "linux")))]
    let task_files = task_files_selection(history.as_ref())?;
    let (assets, installed_about_frontend, installed_presentation, anchored_graph) =
        load_assets(&public, frontend_selection)?;
    #[cfg(not(unix))]
    let _ = (installed_about_frontend, installed_presentation);
    #[cfg(not(target_os = "linux"))]
    let _ = anchored_graph;
    #[cfg(target_os = "linux")]
    let monaco = monaco_vendor::Monaco::open(&public)?.map(MonacoMount::new);
    let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)).await?;
    let addr = listener.local_addr()?;
    let bootstrap = secret::<24>()?;
    #[cfg(target_os = "linux")]
    let tool_catalog = mcp.as_ref()
        .and_then(|((_, grant), _)| grant.as_ref())
        .map_or_else(Vec::new, |grant| grant.dashboard_tool_catalog());
    #[cfg(not(target_os = "linux"))]
    let tool_catalog = Vec::new();
    #[cfg(target_os = "linux")]
    let mounted_tools = mcp.as_ref().map(|((_, grant), _)| {
        grant
            .as_ref()
            .map_or(0, |grant| grant.released_tool_names().len())
    });
    #[cfg(not(target_os = "linux"))]
    let mounted_tools = None;
    let health = health::LocalHealth::new(addr.port(), mounted_tools);
    #[cfg(target_os = "linux")]
    let local_read_evidence = mounted_tools.filter(|count| *count != 0).map(|_| relai_rust::http::LocalReadEvidence::default());
    #[cfg(unix)]
    let mut state_dir_label = None;
    #[cfg(not(unix))]
    let state_dir_label = None;
    #[cfg(unix)]
    let mut workspace_writes = None;
    #[cfg(unix)]
    let mut diagnostics = diagnostics::Diagnostics::default();
    #[cfg(target_os = "linux")]
    let storage_role = storage_peer.as_ref().and_then(|_| owned_storage::DashboardOnly::admit(
        managed, installed_about_frontend && anchored_graph && picker.as_ref().and_then(|p|p.browse_lease()).is_some(),
        mcp.is_some() || history.is_some() || work.is_some() || retained_goal.is_some() || task_files.is_some()
            || committed_selection.is_some() || frontend_selection.is_some(),
    ));
    #[cfg(target_os = "linux")]
    let mut owned_layout = None;
    #[cfg(target_os = "linux")]
    let mut analytics_layout = None;
    #[cfg(target_os = "linux")]
    let mut diagnostic_preference = None;
    #[cfg(target_os="linux")]
    let mut installed_extensions=None;
    #[cfg(target_os="linux")]
    let mut owned_setup = None;
    #[cfg(target_os="linux")]
    let mut owned_setup_scope=false;
    #[cfg(unix)]
    let overview = if env::var_os("REL_AI_MCP_CONFIG").is_some_and(|v| !v.is_empty())
        || (installed_about_frontend && managed)
    {
        let location = relai_rust::normal_config::ConfigLocation::from_process()?;
        let config = if env::var_os("REL_AI_MCP_CONFIG").is_some_and(|v| !v.is_empty()) {
            location.read()?
        } else {
            // Normal managed desktop startup uses its standard owner settings
            // slot, exactly as the released application does on initial launch.
            location.ensure()?
        };
        #[cfg(target_os = "linux")]
        if let Some(selected)=committed_selection {
            let history=history.as_ref().ok_or("Retained Diff history is unavailable.")?;
            committed_diff=Some(relai_rust::dashboard_history::DashboardCommittedDiff::capture(
                history, selected, &location, &config,
            )?);
        }
        #[cfg(target_os = "linux")]
        if let Some(role)=storage_role {
            owned_layout=relai_rust::normal_config::OwnedDefaultStorage::admit(&location,&config).ok().map(|layout|(role,layout));
        }
        #[cfg(target_os = "linux")]
        if analytics_peer.is_some() && storage_role.is_some()
            && let Some(lease)=picker.as_ref().and_then(|p|p.browse_lease())
            && let Ok(layout)=relai_rust::normal_config::OwnedDefaultStorage::admit(&location,&config)
        {
            analytics_layout=Some((layout,lease));
        }
        #[cfg(target_os = "linux")]
        if storage_role.is_some()
            && let Some(owner) = picker.as_ref().and_then(|p| p.browse_lease())
            && let Ok(layout) = relai_rust::normal_config::OwnedDefaultStorage::admit(&location, &config)
        {
            diagnostic_preference = Some(diagnostic_preference::Store::new(layout, owner));
        }
        #[cfg(target_os="linux")]
        if cfg!(feature="extensions-installed-read-preview") && storage_role.is_some()
            && let Some(lease)=picker.as_ref().and_then(|p|p.browse_lease())
        {
            let read=installed_extensions_view::from_owned_default_profile(location.clone(),config.clone());
            installed_extensions=Some((Arc::new(read),lease));
        }
        diagnostics = diagnostics::Diagnostics::new(&config);
        let state_dir = location.state_dir(&config);
        state_dir_label = Some(state_dir.clone());
        let config_path = location.config_path().to_owned();
        #[cfg(target_os = "linux")]
        let sealed_cold_history = cold_overview_role && history.as_mut().is_some_and(|closed| {
            closed.admit_interrupted_view(&state_dir, &config_path)
        });
        #[cfg(all(unix, not(target_os = "linux")))]
        let sealed_cold_history = false;
        #[cfg(target_os = "linux")]
        let setup_status_directory = if managed {
            location.setup_status_directory(&state_dir)
        } else {
            None
        };
        #[cfg(target_os="linux")]
        if storage_role.is_some()
            && let Some(lease) = picker.as_ref().and_then(|p| p.browse_lease())
            && let Some(owner_profile) = env::var_os("REL_AI_RUST_SETUP_OWNER_PROFILE")
            && let Some(profile) = location.config_path().parent().and_then(Path::parent)
                .map(|home| home.join(".config/Rel.AI MCP"))
            && let Some(legacy) = location.setup_status_directory(&state_dir)
            && let Ok(layout) = relai_rust::normal_config::OwnedDefaultStorage::admit(&location,&config)
        {
            owned_setup_scope=true;
            owned_setup = owned_setup::Store::admit(profile,&owner_profile,legacy,layout,lease).ok().map(Arc::new);
        }
        // Do not leave grants anchored to a stale config after a save.
        #[cfg(target_os = "linux")]
        let writable = mcp.is_none();
        #[cfg(not(target_os = "linux"))]
        let writable = true;
        if writable {
            workspace_writes = Some(workspace_write::WorkspaceWrites::new(location));
        }
        #[cfg(target_os = "linux")]
        let tools = mcp
            .as_ref()
            .and_then(|((_, grant), _)| grant.as_ref())
            .map_or(&[] as &[&str], |grant| grant.released_tool_names());
        #[cfg(not(target_os = "linux"))]
        let tools = &[];
        let overview=overview::Overview::new(
            config,
            config_path,
            state_dir,
            secret::<18>()?,
            addr.port(),
            tools,
            installed_presentation,
            #[cfg(target_os = "linux")]
            setup_status_directory,
        );
        let overview = overview.with_sealed_cold_history(sealed_cold_history);
        #[cfg(target_os="linux")]
        let overview=overview.with_owned_setup(owned_setup.clone(),owned_setup_scope)
            .with_local_read(local_read_evidence.clone());
        Some(Arc::new(overview.with_local_transport(health)))
    } else {
        None
    };
    #[cfg(unix)]
    let events = match overview {
        Some(overview) => Some(events::Events::new(
            overview,
            history.clone(),
            secret::<18>()?,
        )),
        None => None,
    };
    #[cfg(unix)]
    let shutdown_events = events.clone();
    #[cfg(target_os = "linux")]
    let dashboard_work = work
        .as_ref()
        .map(|attachment| attachment.dashboard_reader())
        .transpose()
        .map_err(|fault| fault.code())?;
    #[cfg(target_os = "linux")]
    let (mcp_router, repository_lane) = match mcp {
        Some(((config, grant), token)) => {
            let (router, lane) =
                relai_rust::http::release_router(config, token, addr.port(), grant, work, local_read_evidence.clone())?;
            (Some(router), lane)
        }
        None => (None, None),
    };
    let state = Dashboard {
        host: addr.to_string(),
        origin: format!("http://{addr}"),
        assets: Arc::new(assets),
        #[cfg(target_os = "linux")]
        monaco,
        health,
        tool_catalog,
        #[cfg(target_os = "linux")]
        local_read_evidence,
        #[cfg(unix)]
        diagnostics,
        #[cfg(target_os = "linux")]
        repository_lane,
        #[cfg(target_os = "linux")]
        resource_memory: Default::default(),
        state_dir_label,
        session: Arc::new(Mutex::new(Session {
            bootstrap: Some((digest(&bootstrap), Instant::now())),
            cookie: None,
            #[cfg(target_os = "linux")]
            native_anchor: if anchored_graph && managed && mcp_router.is_none() {
                picker.as_ref().and_then(|picker| picker.browse_lease())
                    .map(browse_bootstrap::BootstrapAnchor::new)
            } else {
                None
            },
        })),
        #[cfg(unix)]
        history,
        #[cfg(unix)]
        retained_validation_notice: installed_presentation
            & RETAINED_VALIDATION_NOTICE_PRESENTATION
            != 0,
        #[cfg(unix)]
        task_files,
        #[cfg(target_os = "linux")]
        committed_diff,
        #[cfg(unix)]
        retained_goal,
        #[cfg(unix)]
        events,
        #[cfg(unix)]
        workspace_writes,
        #[cfg(target_os = "linux")]
        dashboard_work,
        #[cfg(target_os="linux")]
        owned_setup,
        #[cfg(target_os = "linux")]
        diagnostic_preference,
        #[cfg(target_os="linux")]
        installed_extensions,
    };
    #[cfg(target_os = "linux")]
    let native_session = Arc::clone(&state.session);
    #[cfg(target_os = "linux")]
    let native_sink = if anchored_graph && managed && picker.is_some() {
        match (state.workspace_writes.clone(), std::env::current_dir()) {
            (Some(writes), Ok(cwd)) => Some(owned_browse_loop::NativeWriteContext {
                writes,
                cwd,
                events: state.events.clone(),
            }),
            _ => None,
        }
    } else {None};
    let router = Router::new().fallback(handle).with_state(state);
    #[cfg(target_os = "linux")]
    let router = match mcp_router {
        Some(mcp_router) => router.merge(mcp_router),
        None => router,
    };
    #[cfg(all(windows, feature = "windows-native-mcp-discovery"))]
    let router = match windows_mcp {
        Some(token) => router.merge(relai_rust::http::windows_discovery_router(token, addr.port())?),
        None => router,
    };
    #[cfg(target_os = "linux")]
    let storage_owner=storage_peer.map(|peer|peer.start(owned_layout)).transpose()?;
    #[cfg(target_os = "linux")]
    let analytics_owner=analytics_peer.map(|peer|peer.start(analytics_layout,native_session.clone())).transpose()?;
    // The Rust desktop parent reads this once through its private child pipe.
    // Do not emit any URL or session cookie to diagnostic logs.
    {
        let mut private = std::io::stdout().lock();
        writeln!(
            private,
            "{}",
            json!({"port":addr.port(),"bootstrap":bootstrap})
        )?;
        private.flush()?;
    }
    let server = axum::serve(listener, router);
    if managed {
        let (send, receive) = tokio::sync::oneshot::channel();
        let (report, terminal) = tokio::sync::oneshot::channel();
        // Preserve the sole existing parent input pipe. The watcher signals
        // retirement even on a read error; only observed EOF certifies clean.
        std::thread::Builder::new()
            .name("relai-parent-pipe".into())
            .spawn(move || {
                let outcome = managed_parent_end::observe(std::io::stdin().lock());
                let _ = send.send(outcome);
            })?;
        server
            .with_graceful_shutdown(async move {
                #[cfg(target_os = "linux")]
                let outcome = folder_picker_lifetime::close_before_grace(
                    receive, picker, &native_session, native_sink,
                ).await;
                #[cfg(not(target_os = "linux"))]
                let outcome = ParentEnd::from_monitor(receive.await.ok());
                #[cfg(target_os = "linux")]
                if let Some(owner)=storage_owner {owner.retire().await;}
                #[cfg(target_os = "linux")]
                if let Some(owner)=analytics_owner {owner.retire().await;}
                #[cfg(unix)]
                if let Some(events) = shutdown_events {
                    events.close().await;
                }
                let _ = report.send(outcome);
            })
            .await?;
        ParentEnd::from_monitor(terminal.await.ok()).confirm_eof()?;
    } else {
        server.await?;
    }
    Ok(())
}

#[cfg(all(windows, feature = "windows-native-mcp-discovery"))]
fn windows_discovery_token(config: &Path) -> Result<String, &'static str> {
    if !config.is_absolute() {
        return Err("Windows discovery profile refused: absolute-path.");
    }
    let location = relai_config_domain::ConfigLocation::from_parts(
        env::home_dir().ok_or("Windows discovery profile refused: home-context.")?,
        env::current_dir().map_err(|_| "Windows discovery profile refused: cwd-context.")?,
        Some(config.as_os_str().to_owned()),
        None,
    )
    .map_err(|_| "Windows discovery profile refused: location.")?;
    let raw = location
        .read_owned_windows_primary(relai_config_domain::CONFIG_LIMIT)
        // No paths or OS details leave this nondefault startup. A refusal
        // still comes from the unchanged NTFS primary admission.
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => "Windows discovery profile refused: primary-missing.",
            std::io::ErrorKind::InvalidInput | std::io::ErrorKind::NotADirectory => {
                "Windows discovery profile refused: primary-path."
            }
            std::io::ErrorKind::PermissionDenied => {
                "Windows discovery profile refused: primary-denied."
            }
            _ => "Windows discovery profile refused: primary-read.",
        })?;
    if raw.get("version").and_then(serde_json::Value::as_u64) != Some(7) {
        return Err("Windows discovery profile refused: version.");
    }
    // Like the Linux managed MCP role, the owner supplies the credential.
    // Do not use an HTTP field, a Work credential or any configured grant.
    env::var("REL_AI_MCP_TOKEN")
        .map_err(|_| "Local MCP requires an owner-provided REL_AI_MCP_TOKEN.")
}

#[cfg(unix)]
fn retained_goal_selection(
    goal_dir: Option<&Path>,
    history_dir: Option<&Path>,
) -> Result<Option<relai_rust::dashboard_history::DashboardRetainedGoal>, &'static str> {
    use std::os::unix::fs::MetadataExt;
    match (
        goal_dir,
        env::var("REL_AI_RETAINED_GOAL_TASK"),
        env::var("REL_AI_RETAINED_GOAL_OWNER_FINGERPRINT"),
    ) {
        (None, Err(env::VarError::NotPresent), Err(env::VarError::NotPresent)) => Ok(None),
        (Some(directory), Ok(task), Ok(owner)) => {
            // Only a separately and explicitly selected closed owner record.
            // An environment label is never proof by itself, and a goal-only
            // database is never used by Overview, Changes or general History.
            const INVALID: &str = "Invalid separately closed retained Goal selection.";
            if !directory.is_absolute()
                || task.len() != 36
                || !task.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
                || owner.len() != 43
                || !owner
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return Err(INVALID);
            }
            let actual = directory.canonicalize().map_err(|_| INVALID)?;
            if actual != directory {
                return Err(INVALID);
            }
            if let Some(history) = history_dir {
                let match_path = history.canonicalize().map_err(|_| INVALID)? == actual;
                let ordinary_meta = fs::metadata(history).map_err(|_| INVALID)?;
                let goal_meta = fs::metadata(&actual).map_err(|_| INVALID)?;
                if match_path
                    || (ordinary_meta.dev(), ordinary_meta.ino())
                        == (goal_meta.dev(), goal_meta.ino())
                {
                    return Err(INVALID);
                }
            }
            let sealed =
                relai_rust::dashboard_history::DashboardHistory::open_closed_state_dir(&actual)?;
            sealed.grant_retained_goal(&task, &owner).map(Some)
        }
        _ => Err("Incomplete retained Goal startup selection."),
    }
}

#[cfg(target_os = "linux")]
fn committed_diff_selection(
    history: Option<&relai_rust::dashboard_history::DashboardHistory>,
    isolated: bool,
) -> Result<Option<relai_rust::dashboard_history::CommittedSelection>, &'static str> {
    use relai_rust::dashboard_history::CommittedSelection;
    const D: &str = "Invalid or unsupported closed retained Diff selection.";
    use std::env::VarError::NotPresent;
    let (file, second_file, head) = match (
        env::var("REL_AI_TASK_FILES_DIFF_LEAF"),
        env::var("REL_AI_TASK_FILES_DIFF_LEAVES"),
        env::var("REL_AI_TASK_FILES_DIFF_HEAD"),
    ) {
        (Err(NotPresent), Err(NotPresent), Err(NotPresent)) => return Ok(None),
        (Ok(file), Err(NotPresent), Ok(head)) if isolated => (file, None, head),
        (Err(NotPresent), Ok(raw), Ok(head)) if isolated && raw.len() <= 256 => {
            let [one, two]: [String; 2] = serde_json::from_str(&raw).map_err(|_| D)?;
            if one.is_empty() || two.is_empty() || one.eq_ignore_ascii_case(&two) {
                return Err(D);
            }
            (one, Some(two), head)
        }
        _ => return Err(D),
    };
    let history=history.ok_or(D)?;
    let config_path=PathBuf::from(env::var_os("REL_AI_MCP_CONFIG").ok_or(D)?);
    let state_path=PathBuf::from(env::var_os("REL_AI_MCP_STATE_DIR").ok_or(D)?);
    if !history.diff_state_is_separate(&state_path) || !config_path.is_absolute() {
        return Err(D);
    }
    let selected=CommittedSelection {
        task:env::var("REL_AI_TASK_FILES_TASK").map_err(|_| D)?,
        workspace:env::var("REL_AI_TASK_FILES_WORKSPACE").map_err(|_| D)?,
        owner:env::var("REL_AI_TASK_FILES_OWNER_FINGERPRINT").map_err(|_| D)?,
        file,second_file,head,
    };
    Ok(Some(selected))
}

#[cfg(unix)]
fn task_files_selection(
    history: Option<&relai_rust::dashboard_history::DashboardHistory>,
) -> Result<Option<relai_rust::dashboard_history::DashboardTaskFiles>, &'static str> {
    match (
        env::var("REL_AI_TASK_FILES_TASK"),
        env::var("REL_AI_TASK_FILES_WORKSPACE"),
        env::var("REL_AI_TASK_FILES_OWNER_FINGERPRINT"),
    ) {
        (
            Err(env::VarError::NotPresent),
            Err(env::VarError::NotPresent),
            Err(env::VarError::NotPresent),
        ) => Ok(None),
        (Ok(task), Ok(workspace), Ok(owner)) => {
            let history = history
                .ok_or("Dashboard Changes selection requires an explicit closed History source.")?;
            history
                .grant_task_files(&task, &workspace, &owner)
                .map(Some)
        }
        _ => Err("Incomplete Dashboard Changes startup selection."),
    }
}

type ReleaseAssets = BTreeMap<String, Bytes>;

fn load_assets(
    public: &Path,
    explicit_frontend: Option<&str>,
) -> Result<(ReleaseAssets, bool, u8, bool), Box<dyn std::error::Error>> {
    if !public.is_absolute() {
        return Err("The release assets directory must be absolute".into());
    }
    let root = public.canonicalize()?;
    let generated = root.join("dashboard-generated-manifest.json");
    if generated.canonicalize()? != generated || !fs::metadata(&generated)?.is_file() {
        return Err("Invalid release asset manifest path".into());
    }
    let mut bytes = Vec::new();
    fs::File::open(generated)?
        .take(64 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 64 * 1024 {
        return Err("Invalid release asset manifest size".into());
    }
    let digest = format!("{:x}", Sha256::digest(&bytes));
    if explicit_frontend.is_some_and(|given| given != digest) {
        return Err("Unsupported release asset manifest".into());
    }
    let graph =
        frontend_asset_catalog::lookup(&digest).ok_or("Unsupported release asset manifest")?;
    let hashes: BTreeMap<String, String> = serde_json::from_str(graph.assets)?;
    let mut assets = BTreeMap::new();
    for (path, hash) in hashes {
        let file = root.join(&path);
        let checked = file.canonicalize()?;
        if checked != file || !fs::metadata(&checked)?.is_file() {
            return Err("Invalid release asset path".into());
        }
        let mut data = Vec::new();
        fs::File::open(&checked)?
            .take(1024 * 1024 + 1)
            .read_to_end(&mut data)?;
        if data.len() > 1024 * 1024 || format!("{:x}", Sha256::digest(&data)) != hash {
            return Err(format!("Unexpected release asset bytes: {path}").into());
        }
        assets.insert(path, Bytes::from(data));
    }
    // Only the exact tested release graph can produce a candidate. The catalog
    // and complete per-asset digest checks still run before this comparison.
    let anchored_graph = digest == frontend_asset_catalog::NATIVE_CREATE_SUBMIT_GRAPH;
    Ok((assets, graph.about_frontend, graph.presentation, anchored_graph))
}

fn secret<const N: usize>() -> Result<String, &'static str> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| "OS randomness unavailable")?;
    Ok(general_purpose::URL_SAFE_NO_PAD.encode(bytes))
}

fn digest(s: &str) -> [u8; 32] {
    Sha256::digest(s.as_bytes()).into()
}

fn header_one<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let first = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(first)
}

fn auth_failure() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({
            "ok": false,
            "errorCode": "dashboard_unavailable",
            "error": "Dashboard authorization expired. Reopen the dashboard from the Rel.AI desktop app.",
            "title": "Dashboard is unavailable",
            "recovery": {
                "message": "Try opening the dashboard again. Use the backup connection window only if it still does not load.",
                "actionLabel": "Retry dashboard", "href": "#home", "retryable": true
            }
        })),
    ).into_response()
}

/// Bundled installed-version notes only. No network, remote updater data,
/// download path, or filesystem read is used by this Dashboard request.
fn bundled_release_notes() -> Response {
    const MARKDOWN: &str = include_str!("../release_dashboard/bundled-release-changelog.md");
    static BODY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let body = BODY.get_or_init(|| {
        let notes = release_notes::dashboard_release_notes(Some(MARKDOWN), "1.3.0");
        let mut text = serde_json::to_string(&notes).expect("compiled release notes are serializable");
        text.push('\n');
        text
    });
    ([(header::CONTENT_TYPE, "application/json; charset=utf-8")], body.as_str()).into_response()
}

#[cfg(target_os = "linux")]
#[derive(Clone)]
struct MonacoMount {
    vendor: Arc<monaco_vendor::Monaco>,
    reads: Arc<tokio::sync::Semaphore>,
    outstanding: Arc<tokio::sync::Semaphore>,
}

#[cfg(target_os = "linux")]
impl MonacoMount {
    fn new(vendor: monaco_vendor::Monaco) -> Self {
        Self {
            vendor: Arc::new(vendor),
            reads: Arc::new(tokio::sync::Semaphore::new(4)),
            outstanding: Arc::new(tokio::sync::Semaphore::new(24)),
        }
    }

    async fn get(&self, name:&str)->Response {
        if name.contains("..") {
            return (StatusCode::BAD_REQUEST,"Bad path").into_response();
        }
        let Ok(admitted)=self.outstanding.clone().try_acquire_owned() else {
            return vendor_busy();
        };
        let Ok(Ok(permit))=tokio::time::timeout(Duration::from_secs(3),self.reads.clone().acquire_owned()).await else {
            return vendor_busy();
        };
        let vendor=Arc::clone(&self.vendor);
        let name=name.to_owned();
        let result=tokio::task::spawn_blocking(move||{
            let _permits=(admitted,permit);
            vendor.get(&name)
        }).await;
        match result {
            Ok(Ok(Some((data,mime))))=>(
                [(header::CONTENT_TYPE,mime),
                 (header::CACHE_CONTROL,"private, max-age=60"),
                 (header::X_CONTENT_TYPE_OPTIONS,"nosniff")],
                data,
            ).into_response(),
            _=>vendor_missing(),
        }
    }
}

#[cfg(target_os = "linux")]
fn vendor_missing()->Response {
    (StatusCode::NOT_FOUND,[(header::CACHE_CONTROL,"no-store")],"Not found").into_response()
}

#[cfg(target_os = "linux")]
fn vendor_busy()->Response {
    (StatusCode::SERVICE_UNAVAILABLE,[(header::CACHE_CONTROL,"no-store")],"Editor assets are temporarily unavailable").into_response()
}

fn locked_response(status: StatusCode, message: &'static str) -> Response {
    (status, Json(json!({"ok":false,"error":message}))).into_response()
}

// Preserve the release fallback until there is a live, verified native
// chooser. This route does not interpret paths, consume the request body,
// show a native dialog, issue approval, or modify any runtime state.
fn unavailable_folder_picker(app: &Dashboard, req: &Request) -> Response {
    let mut response = if authorize(app, req, false).is_none() {
        auth_failure()
    } else if header_one(req.headers(), "origin") != Some(&app.origin)
        || req.uri().query().is_some()
    {
        locked_response(
            StatusCode::FORBIDDEN,
            "Same-origin Dashboard write required.",
        )
    } else {
        Json(json!({
            "ok": false,
            "unsupported": true,
            "error": "Native folder picker is only available in the Rel.AI desktop launcher."
        }))
        .into_response()
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(target_os="linux")]
async fn save_owned_setup(app:&Dashboard, req:Request, store:&Arc<owned_setup::Store>)->Response {
    use owned_setup::{MAX_BODY,Outcome};
    let Some(auth)=authorize(app,&req,false) else{return auth_failure()};
    let original=digest(&auth.cookie);
    drop(auth);
    if header_one(req.headers(),"origin")!=Some(&app.origin) || req.uri().query().is_some(){
        return locked_response(StatusCode::FORBIDDEN,"Same-origin Dashboard write required.");
    }
    if header_one(req.headers(),"content-type")!=Some("application/json"){
        return locked_response(StatusCode::UNSUPPORTED_MEDIA_TYPE,"Setup Guide expects JSON.");
    }
    let body=match tokio::time::timeout(Duration::from_secs(1), axum::body::to_bytes(req.into_body(),MAX_BODY)).await{
        Ok(Ok(bytes))=>bytes,
        _=>return locked_response(StatusCode::BAD_REQUEST,"Setup Guide request unavailable."),
    };
    let Some(input)=owned_setup::input(&body) else{
        return locked_response(StatusCode::BAD_REQUEST,"Unsupported Setup Guide request.");
    };
    // The stock renderer may automatically sync during initial navigation.
    // Allow a short interval for the independent native commit; neither the
    // HTTP cookie nor the renderer can satisfy that latch.
    let deadline=Instant::now()+Duration::from_millis(800);
    let forbidden=||locked_response(StatusCode::FORBIDDEN,"Only the current native Dashboard session can save Setup Guide progress.");
    let unavailable=||locked_response(StatusCode::SERVICE_UNAVAILABLE,"Setup Guide progress could not be confirmed.");
    let mut busy=false;
    loop {
        let cookie=app.session.lock().ok().and_then(|session|session.cookie)
            .filter(|(d,_)| bool::from(d.ct_eq(&original)));
        let now=Instant::now();
        let admitted=store.owns_session(now,cookie);
        if busy && !admitted {
            return forbidden();
        }
        if now>=deadline {
            return if busy && admitted {unavailable()} else {forbidden()};
        }
        if admitted {
            // The stock automatic pending save can briefly overlap explicit
            // Skip. Retry only an unacquired private flock, not a conflict or
            // an uncertain write. Both waits share the original deadline.
            let session=Arc::clone(&app.session);
            let owner=Arc::clone(store);
            let result=tokio::task::spawn_blocking(move || owner.apply(input,deadline,||
                session.lock().ok().and_then(|state|state.cookie)
                    .filter(|(digest,_)| bool::from(digest.ct_eq(&original))))).await;
            match result {
                Ok(Outcome::Busy)=>busy=true,
                Ok(Outcome::Saved)=>return Json(json!({"ok":true})).into_response(),
                Ok(Outcome::Refused)=>return locked_response(StatusCode::CONFLICT,"Setup Guide progress is already terminal or cannot be confirmed."),
                Ok(Outcome::NotOwned)=>return forbidden(),
                _=>return unavailable(),
            }
        }
        tokio::time::sleep_until(deadline.min(now+Duration::from_millis(25)).into()).await;
    }
}

async fn handle(State(app): State<Dashboard>, req: Request) -> Response {
    let headers = req.headers();
    if header_one(headers, "host") != Some(&app.host)
        || (headers.contains_key("origin") && header_one(headers, "origin") != Some(&app.origin))
        || [
            "forwarded",
            "x-forwarded-host",
            "x-forwarded-proto",
            "x-forwarded-for",
        ]
        .iter()
        .any(|key| headers.contains_key(*key))
    {
        locked_response(
            StatusCode::FORBIDDEN,
            "Only this local Rel.AI server is accepted.",
        )
    } else {
        #[cfg(target_os="linux")]
        if req.method()==Method::POST && req.uri().path()=="/api/onboarding/complete"
            && let Some(store)=app.owned_setup.as_ref()
        {
            let mut response=save_owned_setup(&app,req,store).await;
            response.headers_mut().insert(header::CACHE_CONTROL,HeaderValue::from_static("no-store"));
            return response;
        }
        #[cfg(target_os = "linux")]
        if req.method() == Method::POST && req.uri().path() == diagnostic_preference::ROUTE {
            let mut response = diagnostic_preference::save(&app, req).await;
            response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            return response;
        }
        if req.method() == Method::POST && req.uri().path() == "/api/pick-folder" {
            return unavailable_folder_picker(&app, &req);
        }
        #[cfg(unix)]
        if req.method() == Method::POST && req.uri().path() == "/api/workspaces" {
            let mut response = workspace_write::upsert(&app, req).await;
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            return response;
        }
        if req.method() == Method::HEAD && public_head_target(req.uri()) {
            // Preserve the tagged public GET's status and metadata without
            // consuming dashboard setup or running a private GET handler.
            let mut response = route(&app, req).await;
            *response.body_mut() = axum::body::Body::empty();
            response
        } else if req.method() != Method::GET {
            locked_response(StatusCode::METHOD_NOT_ALLOWED, "Method not available.")
        } else {
            route(&app, req).await
        }
    }
}

fn public_head_target(uri: &axum::http::Uri) -> bool {
    let path = uri.path();
    (path == "/health" && uri.query().is_none()) || public_asset_path(path).is_some()
}

fn public_asset_path(path: &str) -> Option<&str> {
    path.strip_prefix("/public/")
        .or_else(|| path.strip_prefix("/assets/").map(|_| &path[1..]))
        .or((path == "/favicon.ico").then_some("assets/favicon.ico"))
}

async fn route(app: &Dashboard, req: Request) -> Response {
    let path = req.uri().path();
    if path == "/health" && req.uri().query().is_none() {
        return app.health.public_response();
    }
    if let Some(asset) = public_asset_path(path) {
        return asset_response(app, asset);
    }

    #[cfg(target_os = "linux")]
    if let Some(asset)=path.strip_prefix("/vendor/monaco/") {
        // Same local static header and GET checks as the ordinary graph.
        // Query fields, bootstrap cookies and API credentials do not select a file.
        return match app.monaco.as_ref() {
            Some(mount)=>mount.get(asset).await,
            None=>vendor_missing(),
        };
    }

    let session = authorize(app, &req, path == "/dashboard");
    let mut response = match (path, &session) {
        (_, None) => auth_failure(),
        ("/dashboard", Some(_)) => html(),
        #[cfg(target_os = "linux")]
        ("/api/workspace/preflight", Some(_)) => {
            project_preflight::get(app.events.as_ref(), req.uri().query()).await
        }
        #[cfg(target_os = "linux")]
        (diagnostic_preference::ROUTE, Some(auth)) => diagnostic_preference::get(app, &auth.cookie).await,
        ("/api/release-notes", Some(_)) => bundled_release_notes(),
        // No browser preview provider is mounted. Match the released
        // absent-provider status without accepting a session or a path.
        ("/api/browser/preview", Some(_)) => {
            Json(json!({"ok":true,"available":false,"active":false})).into_response()
        }
        ("/api/tools", Some(_)) => Json(&app.tool_catalog).into_response(),
        #[cfg(target_os = "linux")]
        ("/api/onboarding/status", Some(_)) => {
            // Like the release, this GET has no input. Ignore any query rather
            // than letting URL fields choose a directory, workspace or state.
            let status = match &app.events {
                Some(events) => events.setup_status().await,
                None => None,
            };
            match status {
                Some(mut body) => {
                    body["ok"] = json!(true);
                    Json(body).into_response()
                }
                None => locked_response(StatusCode::SERVICE_UNAVAILABLE, "Setup Guide status unavailable."),
            }
        }
        #[cfg(target_os = "linux")]
        ("/api/extensions", Some(auth)) if cfg!(feature="extensions-installed-read-preview") => {
            let nonce=digest(&auth.cookie);
            let current=||{
                app.session.lock().ok().is_some_and(|current|{
                    current.cookie.is_some_and(|(active,issued)|
                        issued.elapsed() < SESSION_LIFETIME && bool::from(active.ct_eq(&nonce)))
                })
            };
            let owner=app.installed_extensions.as_ref().map(|(read,_)|Arc::clone(read));
            let lease=app.installed_extensions.as_ref().map(|(_,lease)|lease.clone());
            let session=Arc::clone(&app.session);
            let native=Arc::new(move||{
                lease.as_ref().is_some_and(|lease|session.lock().ok().is_some_and(|state|
                    lease.owns_setup_session(Instant::now(),state.cookie.filter(|(active,_)|bool::from(active.ct_eq(&nonce))))))
            });
            installed_extensions_view::get(req.uri().query(),owner,current,native).await
        },
        #[cfg(target_os = "linux")]
        ("/api/diagnostics" | "/api/diagnostics/export", Some(_)) => {
            let exporting = path == "/api/diagnostics/export";
            if exporting && header_one(req.headers(), "x-relai-diagnostic-export") != Some("1") {
                locked_response(
                    StatusCode::BAD_REQUEST,
                    "Use Export support information from the local Dashboard.",
                )
            } else {
                let report =
                    app.diagnostics
                        .get(app.health, req.uri().query(), &overview::utc_now(), |alias| {
                        app.events.as_ref().map_or_else(Default::default, |events|
                            events.diagnostic_workspaces(alias))
                    });
                let report = app.diagnostics.with_runtime_checks(report).await;
                let (status, mut body) = relai_rust::repository_lane::RepositoryLane::project(
                    app.repository_lane.as_ref(),
                    report,
                );
                // On-screen only. The strict closed export shape is neither
                // a CPU/memory probe trigger nor a destination for its data.
                if !exporting && status == 200 {
                    app.resource_memory.project(&mut body).await;
                }
                let status =
                    StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
                if exporting && status == StatusCode::OK {
                    export_diagnostic_response(&body)
                } else {
                    (status, Json(body)).into_response()
                }
            }
        }
        #[cfg(target_os = "linux")]
        ("/api/dashboard/v10", Some(auth)) if app.events.is_some() => {
            Json(local_listener_view::snapshot(app, req.uri().query(), &auth.cookie).await)
                .into_response()
        }
        (_, Some(_)) => authorized_route(app, &req),
    };
    if let Some(session) = session {
        #[cfg(target_os = "linux")]
        if response.status() == StatusCode::OK && path == "/dashboard" && session.fresh_bootstrap
            && optional_header_equals(req.headers(), "sec-fetch-dest", "document")
            && optional_header_equals(req.headers(), "sec-fetch-mode", "navigate")
            && let Ok(mut state) = app.session.lock()
            && let Some(anchor) = &mut state.native_anchor
            && let Some(marker) = anchor.issue(req.uri().query(), Instant::now(), digest(&session.cookie))
            && let Ok(header) = HeaderValue::from_str(&marker)
        {
            response.headers_mut().insert(browse_bootstrap::RESPONSE_MARKER, header);
        }
        let session = session.cookie;
        let value = format!("{COOKIE}={session}; HttpOnly; SameSite=Strict; Path=/; Max-Age=43200");
        if let Ok(cookie) = HeaderValue::from_str(&value) {
            response.headers_mut().insert(header::SET_COOKIE, cookie);
        }
    }
    let sse = path == "/events"
        && response.status() == StatusCode::OK
        && response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("text/event-stream"));
    if !sse {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    response
}

#[cfg(target_os = "linux")]
fn export_diagnostic_response(report: &serde_json::Value) -> Response {
    let Some((filename, bytes)) = diagnostics_export::export(report, &overview::utc_now()) else {
        return locked_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "The current troubleshooting report is unavailable.",
        );
    };
    let Ok(disposition) = HeaderValue::try_from(format!("attachment; filename=\"{filename}\""))
    else {
        return locked_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "The current troubleshooting report is unavailable.",
        );
    };
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json; charset=utf-8"),
            ),
            (header::CONTENT_DISPOSITION, disposition),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
        ],
        bytes,
    )
        .into_response()
}

fn authorized_route(app: &Dashboard, req: &Request) -> Response {
    #[cfg(target_os = "linux")]
    if req.uri().path() == "/api/tasks/files"
        && let Some(work) = app.dashboard_work.as_ref()
        && let Some((status, body)) = work.projectless_changes(req.uri().query())
    {
        let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        return (status, Json(body)).into_response();
    }
    #[cfg(target_os = "linux")]
    if let Some((status,body))=app.committed_diff.as_ref()
        .and_then(|lane|lane.get(req.uri().path(),req.uri().query())) {
        let status=StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        return (status,Json(body)).into_response();
    }
    #[cfg(unix)]
    if req.uri().path() == relai_rust::dashboard_history::DashboardTaskFiles::ROUTE
        && let Some(files) = &app.task_files
    {
        let (status, body) = files.get(req.uri().query());
        let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        return (status, Json(body)).into_response();
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    if req.uri().path() == "/api/diagnostics" {
        let report = app
            .diagnostics
            .get(app.health, req.uri().query(), &overview::utc_now(), |alias| {
                app.events.as_ref().map_or_else(Default::default, |events|
                    events.diagnostic_workspaces(alias))
            });
        let (status, body) = report;
        let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        return (status, Json(body)).into_response();
    }
    if req.uri().path() == "/api/connection" && req.uri().query().is_none() {
        #[cfg(unix)]
        let now = overview::utc_now();
        #[cfg(not(unix))]
        let now = String::new();
        let mut body = app.health.connection(app.state_dir_label.as_deref(), &now);
        #[cfg(target_os = "linux")]
        if let Some(evidence) = app.local_read_evidence.as_ref() {
            body["localReadVerified"] = json!(evidence.observed());
        }
        #[cfg(not(target_os = "linux"))]
        let _ = &mut body;
        return Json(body).into_response();
    }
    #[cfg(unix)]
    if req.uri().path() == relai_frontend::about_route::PATH
        && req.uri().query().is_none()
        && app.events.is_some()
        && let Some(body) = relai_frontend::about_route::recipe(relai_frontend::about::About {
            application: overview::APPLICATION,
            ..Default::default()
        })
    {
        return (
            [
                (
                    header::CONTENT_TYPE,
                    relai_frontend::about_route::CONTENT_TYPE,
                ),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ],
            body,
        )
            .into_response();
    }
    #[cfg(unix)]
    if let Some(events) = &app.events {
        match req.uri().path() {
            "/api/dashboard/v10" => {
                return Json(events.snapshot(req.uri().query())).into_response();
            }
            "/events" => return events.open(),
            _ => {}
        }
    }
    #[cfg(unix)]
    if req.uri().path() == "/api/tasks/session"
        && let Some(query) = req.uri().query()
        && url::form_urlencoded::parse(query.as_bytes()).any(|(name, _)| name == "activityWorkspace")
    {
        let Some(history) = app.history.as_ref() else {
            return locked_response(StatusCode::NOT_IMPLEMENTED, "Retained task activity is unavailable.");
        };
        let (status, body) = history.task_activity_view(query);
        let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        return (status, Json(body)).into_response();
    }
    #[cfg(target_os = "linux")]
    if req.uri().path() == "/api/tasks/session"
        && let Some(work) = &app.dashboard_work
        && let Some((status, body)) = work.get(req.uri().query())
    {
        let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        return (status, Json(body)).into_response();
    }
    #[cfg(unix)]
    if req.uri().path() == relai_rust::dashboard_history::DashboardRetainedGoal::ROUTE
        && let Some(goal) = &app.retained_goal
        && let Some((status, body)) = goal.get(req.uri().query())
    {
        let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        return (status, Json(body)).into_response();
    }
    #[cfg(unix)]
    if let Some(history) = app.history.as_ref() {
        if req.uri().path() == "/api/tasks/session" {
            if let Some((status, mut body)) = history.selected_http_reply(req.uri().query()) {
                if app.retained_validation_notice && status == 200 {
                    body.attach_retained_validation_notice();
                }
                let status =
                    StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
                return (status, Json(body)).into_response();
            }
        } else if let Some((status, body)) = history.get(req.uri().path(), req.uri().query()) {
            let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            return (status, Json(body)).into_response();
        }
    }
    #[cfg(target_os = "linux")]
    let has_work_selection = app.dashboard_work.is_some();
    #[cfg(all(unix, not(target_os = "linux")))]
    let has_work_selection = false;
    #[cfg(unix)]
    if req.uri().path() == "/api/tasks/session"
        && (has_work_selection || app.retained_goal.is_some())
    {
        return locked_response(StatusCode::NOT_FOUND, "Work session not found.");
    }
    #[cfg(not(unix))]
    let _ = (app, req);
    locked_response(
        StatusCode::NOT_IMPLEMENTED,
        "This release route is not yet available in the Rust service.",
    )
}

#[cfg(target_os = "linux")]
fn optional_header_equals(headers: &HeaderMap, name: &str, expected: &str) -> bool {
    !headers.contains_key(name) || header_one(headers, name) == Some(expected)
}

struct Authorized {
    cookie: String,
    #[cfg(target_os = "linux")]
    fresh_bootstrap: bool,
}

fn authorize(app: &Dashboard, req: &Request, dashboard: bool) -> Option<Authorized> {
    let mut state = app.session.lock().ok()?;
    let mut cookies = header_one(req.headers(), "cookie")
        .unwrap_or_default()
        .split(';')
        .filter_map(|item| item.trim().strip_prefix("relai_dashboard_session="));
    if let Some(cookie) = cookies.next()
        && cookies.next().is_none()
        && cookie.len() == 43
        && let Some((hash, last_used)) = &mut state.cookie
        && last_used.elapsed() < SESSION_LIFETIME
        && bool::from(hash.ct_eq(&digest(cookie)))
    {
        *last_used = Instant::now();
        return Some(Authorized {
            cookie: cookie.to_owned(),
            #[cfg(target_os = "linux")]
            fresh_bootstrap: false,
        });
    }
    if !dashboard {
        return None;
    }
    let query = req.uri().query()?;
    if query.len() > 1024 {
        return None;
    }
    let mut codes = url::form_urlencoded::parse(query.as_bytes())
        .filter_map(|(name, value)| (name == "bootstrap").then_some(value));
    let code = codes.next()?;
    if code.len() != 32 || codes.next().is_some() {
        return None;
    }
    let (hash, created) = state.bootstrap?;
    if created.elapsed() >= BOOTSTRAP_LIFETIME || !bool::from(hash.ct_eq(&digest(&code))) {
        return None;
    }
    state.bootstrap = None;
    let cookie = secret::<32>().ok()?;
    state.cookie = Some((digest(&cookie), Instant::now()));
    Some(Authorized {
        cookie,
        #[cfg(target_os = "linux")]
        fresh_bootstrap: true,
    })
}

fn html() -> Response {
    let Ok(nonce) = secret::<18>() else {
        return locked_response(StatusCode::SERVICE_UNAVAILABLE, "Dashboard unavailable.");
    };
    let policy = format!(
        "default-src 'self'; script-src 'self' 'nonce-{nonce}'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; connect-src 'self'; worker-src 'self' blob:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'"
    );
    let mut response = (
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        SHELL.replace("{{REL_AI_NONCE}}", &nonce),
    )
        .into_response();
    if let Ok(csp) = HeaderValue::from_str(&policy) {
        response
            .headers_mut()
            .insert(header::CONTENT_SECURITY_POLICY, csp);
    }
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

fn asset_response(app: &Dashboard, path: &str) -> Response {
    let Some(bytes) = app.assets.get(path) else {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    };
    let content_type = match Path::new(path).extension().and_then(|x| x.to_str()) {
        Some("css") => "text/css; charset=utf-8",
        Some("js") => "application/javascript; charset=utf-8",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    };
    let cache = if path.starts_with("dashboard-chunks/") || path.starts_with("dashboard-assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "private, max-age=60"
    };
    let mut response = (
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, cache),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        Body::from(bytes.clone()),
    ).into_response();
    // HEAD discards the body after selecting this same asset. Declare GET's
    // representation length before then, not the length of the empty wire body.
    response
        .headers_mut()
        .insert(header::CONTENT_LENGTH, HeaderValue::from(bytes.len()));
    // Exact fixed graph asset only. Keep the Dashboard document CSP unchanged;
    // the Worker cannot fetch or evaluate dynamic JavaScript.
    if matches!(path, "dashboard-assets/activity-filter-worker-DJr3Sfu5.js" | "dashboard-assets/tasks-text-worker-DK_6GA_t.js" | "dashboard-assets/project-conflicts-worker-04Xe4uJp.js") {
        response.headers_mut().insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("default-src 'none'; script-src 'wasm-unsafe-eval'; connect-src 'none'; object-src 'none'; base-uri 'none'"),
        );
    }
    response
}
