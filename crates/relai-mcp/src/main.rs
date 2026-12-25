#[cfg(any(
    feature = "desktop-update-handoff",
    all(target_os = "linux", feature = "desktop-window-session")
))]
mod desktop_update_handoff;

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    use relai_mcp::{ReadConnection, frames, owner};
    use std::{env, io, path::Path};
    let args: Vec<_> = env::args_os().skip(1).collect();
    #[cfg(target_os = "linux")]
    if matches!(args.as_slice(), [verb] if verb == "--initialize-plain-local-stdio") {
        use std::path::PathBuf;
        let initialize = || -> io::Result<()> {
            let absolute = |key| -> io::Result<PathBuf> {
                env::var_os(key)
                    .map(PathBuf::from)
                    .filter(|path| path.is_absolute())
                    .ok_or_else(|| io::Error::other("missing local setup path"))
            };
            let config = absolute("REL_AI_MCP_CONFIG")?;
            let state = absolute("REL_AI_MCP_STATE_DIR")?;
            let receipt = relai_mcp::unix_local_setup::initialize_cli(&config, &state)?;
            println!("{}", serde_json::to_string(&receipt.cli_receipt()?)?);
            Ok(())
        };
        return initialize().map_err(|_| "Native local setup could not be completed.".into());
    }
    #[cfg(target_os = "linux")]
    if let [mode, transport] = args.as_slice()
        && mode == "--installed-mcp-action"
    {
        return run_installed_action(transport.to_str().unwrap_or_default());
    }
    #[cfg(target_os = "linux")]
    if let [mode, transport, streams] = args.as_slice()
        && mode == "--installed-mcp-action"
        && streams == "--exec-stdio"
    {
        use relai_mcp::installed_action_protocol::{InstalledTransport, serve_installed_exec};
        let role = InstalledTransport::from_parent_argument(transport.to_str().unwrap_or_default())
            .ok_or("Installed native transport is unavailable.")?;
        return serve_installed_exec(role);
    }
    #[cfg(all(windows, feature = "desktop-clipboard-launcher-worker"))]
    if matches!(args.as_slice(), [verb] if verb == "--desktop-clipboard-launcher-worker") {
        return relai_mcp::serve_launcher_clipboard_worker()
            .map_err(|_| "Windows clipboard owner unavailable.".into());
    }
    #[cfg(all(windows, feature = "desktop-tunnel-vault"))]
    if matches!(args.as_slice(), [verb] if verb == "--desktop-tunnel-key") {
        return relai_mcp::serve_desktop_tunnel_key()
            .map_err(|_| "Desktop tunnel credential unavailable.".into());
    }
    #[cfg(all(windows, feature = "desktop-update-handoff"))]
    if matches!(args.as_slice(), [verb] if verb == "--desktop-build-status") {
        return desktop_update_handoff::build_status::serve()
            .map_err(|_| "Desktop build status unavailable.".into());
    }
    #[cfg(all(windows, feature = "desktop-update-handoff"))]
    if matches!(args.as_slice(), [verb] if verb == "--desktop-export-diagnostics") {
        return desktop_update_handoff::diagnostic_export::serve()
            .map_err(|_| "Desktop diagnostic export unavailable.".into());
    }
    #[cfg(feature = "desktop-update-handoff")]
    if matches!(args.as_slice(), [verb] if verb == "--desktop-update-handoff") {
        return desktop_update_handoff::serve()
            .map_err(|_| "Desktop update handoff unavailable.".into());
    }
    // Only the private Electron backend can receive this fixed-profile operation.
    #[cfg(feature = "desktop-window-session")]
    if let [mode, rest @ ..] = args.as_slice()
        && mode == "--desktop-window-session"
    {
        #[cfg(target_os = "linux")]
        if matches!(rest, [verb] if verb == "build-status") {
            return desktop_update_handoff::build_status::serve()
                .map_err(|_| "Desktop build status unavailable.".into());
        }
        #[cfg(target_os = "linux")]
        if matches!(rest, [verb] if verb == "update-check") {
            return desktop_update_handoff::serve_check_time()
                .map_err(|_| "Desktop update-check time unavailable.".into());
        }
        #[cfg(all(windows, feature = "desktop-update-handoff"))]
        if matches!(rest, [verb] if verb == "notification-preferences") {
            return desktop_update_handoff::notification_preferences::serve()
                .map_err(|_| "Desktop notification preferences unavailable.".into());
        }
        #[cfg(all(windows, feature = "desktop-update-handoff"))]
        if matches!(rest, [verb] if verb == "lifecycle-state") {
            return desktop_update_handoff::lifecycle_state::serve()
                .map_err(|_| "Desktop lifecycle state unavailable.".into());
        }
        return relai_mcp::desktop_window_session::shell_command(&env::current_dir()?, rest);
    }
    // Private desktop compatibility invocation. It does not register an MCP
    // tool or accept a path or a program from the dashboard.
    #[cfg(feature = "desktop-project-folder")]
    if let [mode, alias] = args.as_slice()
        && mode == "--desktop-open-project"
    {
        let backend = relai_mcp::embedded::EmbeddedBackend::start(
            relai_config_domain::ConfigLocation::from_process().ok(),
        );
        let result = backend.open_project_folder(alias.to_str().unwrap_or(""));
        backend.close();
        println!("{}", serde_json::to_string(&result)?);
        return Ok(());
    }
    #[cfg(feature = "desktop-project-status")]
    if matches!(args.as_slice(), [flag] if flag == "--desktop-project-file-access") {
        let backend = relai_mcp::embedded::EmbeddedBackend::start(
            relai_config_domain::ConfigLocation::from_process().ok(),
        );
        let result = backend.privacy_status().project_file_access();
        backend.close();
        println!("{}", serde_json::to_string(&result)?);
        return Ok(());
    }
    if matches!(args.as_slice(), [flag] if flag == "--help") {
        println!("relai-mcp --stdio --config <absolute-config>");
        #[cfg(target_os = "linux")]
        println!(
            "For owner-copied projectless Work, add --work-source <absolute-closed-db> --work-copy <absolute-new-private-dir>."
        );
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if let [mode, flag, file, flags @ ..] = args.as_slice()
        && mode == "--stdio"
        && flag == "--config"
        && !flags.is_empty()
    {
        let (work, remaining) = relai_mcp::work::take_work_flags(flags)?;
        if let (Some((source, copy)), []) = (work, remaining) {
            return relai_mcp::work::serve_stdio(Path::new(file), source, copy);
        }
    }
    let [mode, flag, file] = args.as_slice() else {
        return Err("Usage: relai-mcp --stdio --config <absolute-config>".into());
    };
    if mode != "--stdio" || flag != "--config" {
        return Err("Usage: relai-mcp --stdio --config <absolute-config>".into());
    }
    let (cfg, grant) = owner::load_config_and_read_grant(Path::new(file))?;
    let mut connection = ReadConnection::new(grant.as_ref());
    frames::serve_json(
        &mut io::stdin().lock(),
        &mut io::stdout().lock(),
        true,
        |value| connection.dispatch(value, &cfg),
    )
}

#[cfg(target_os = "linux")]
fn run_installed_action(transport: &str) -> Result<(), Box<dyn std::error::Error>> {
    use relai_mcp::installed_action_protocol::{
        InstalledAction, InstalledRequest, InstalledTool, InstalledTransport,
        serve_installed_action,
    };
    use relai_mcp::live_read::{ReadPreparation, WorkSettlementAck};
    use std::{collections::BTreeSet, io};

    let transport = if transport == "dashboard-work-stop" {
        InstalledTransport::DashboardWorkStop
    } else if transport == "dashboard-work-cancel" {
        InstalledTransport::DashboardWorkCancel
    } else {
        InstalledTransport::from_parent_argument(transport)
            .ok_or("Installed native transport is unavailable.")?
    };
    // The supported parent starts one bounded exchange with anonymous OS
    // pipes. The ordinary standalone MCP CLI is not this private channel.
    for descriptor in [libc::STDIN_FILENO, libc::STDOUT_FILENO] {
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: fstat initializes the caller-owned object on success.
        if unsafe { libc::fstat(descriptor, stat.as_mut_ptr()) } != 0 {
            return Err("Installed native channel is unavailable.".into());
        }
        // SAFETY: fstat has succeeded above.
        let kind = unsafe { stat.assume_init() }.st_mode & libc::S_IFMT;
        if !matches!(kind, libc::S_IFIFO | libc::S_IFSOCK) {
            return Err("Installed native channel requires owner pipes.".into());
        }
    }
    serve_installed_action(
        &mut io::stdin().lock(),
        &mut io::stdout().lock(),
        transport,
        |mode, fingerprint, request| {
            let prepare = || {
                let source = relai_config_domain::ConfigLocation::from_process()
                    .map_err(|_| "NATIVE_PROFILE_UNAVAILABLE")?;
                let profile = relai_mcp::live_read::open_live_profile(&source)?;
                // Only these existing local-admin roles are admitted by the
                // transport factories (including explicit loopback developer
                // mode). The saved native config must still opt in to direct
                // filesystem access. Neither a path nor an alias grants it.
                let profile = match mode {
                    InstalledTransport::DashboardWorkStop | InstalledTransport::DashboardWorkCancel => profile,
                    InstalledTransport::Stdio
                    | InstalledTransport::AuthenticatedHttp
                    | InstalledTransport::DeveloperLoopbackHttp => profile.with_local_admin_read(),
                };
                // Roles are minted from actual stock authenticated sessions.
                // Their workspace policy is local admin; the private frame
                // never supplies the grants, config, or any filesystem paths.
                let aliases = profile
                    .config()
                    .get("workspaces")
                    .and_then(serde_json::Value::as_object)
                    .map(|rows| rows.keys().cloned().collect::<BTreeSet<String>>())
                    .unwrap_or_default();
                match request {
                    InstalledRequest::Call {
                        tool: InstalledTool::Read,
                        arguments,
                        ..
                    } => match profile.prepare_read(
                        &arguments,
                        fingerprint,
                        &aliases,
                        mode.connector(),
                    )? {
                        ReadPreparation::Ready(effect) => Ok(InstalledAction::Ready(
                            installed_prepared_read(profile, aliases, effect, mode.connector()),
                        )),
                        ReadPreparation::NeedsSettlement(prepared) => {
                            Ok(InstalledAction::WorkScope {
                                intent: prepared.work_intent().clone(),
                                settle: Box::new(move |receipt| {
                                    let ack = serde_json::from_value::<WorkSettlementAck>(receipt)
                                        .map_err(|_| "NATIVE_WORK_SETTLEMENT_UNAVAILABLE")?;
                                    let effect =
                                        profile.prepare_settled_read(prepared, ack, &aliases)?;
                                    Ok(installed_prepared_read(profile, aliases, effect, mode.connector()))
                                }),
                            })
                        }
                    },
                    InstalledRequest::Call {
                        tool: InstalledTool::Ui, arguments, ..
                    } if matches!(arguments.get("action").and_then(serde_json::Value::as_str), Some("stop" | "viewport" | "snapshot" | "reload" | "screenshot" | "navigate" | "start" | "interact" | "console" | "network")) =>
                        profile.prepare_installed_ui(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Browser, arguments, ..
                    } if matches!(arguments.get("action").and_then(serde_json::Value::as_str), Some("status" | "tabs")) =>
                        profile.prepare_installed_browser_status(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Browser, arguments, ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("open_tab") =>
                        profile.prepare_installed_browser_open_tab(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Browser, arguments, ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("stop") =>
                        profile.prepare_installed_browser_stop(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Browser, arguments, ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("close_tab") =>
                        profile.prepare_installed_browser_close_tab(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Browser, arguments, ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("handoff") =>
                        profile.prepare_installed_browser_handoff(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Browser, arguments, ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("navigate") =>
                        profile.prepare_installed_browser_navigate(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Browser, arguments, ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("snapshot") =>
                        profile.prepare_installed_browser_snapshot(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Browser, arguments, ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("resume") =>
                        profile.prepare_installed_browser_resume(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Browser, arguments, ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("start") =>
                        profile.prepare_installed_browser_start(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Browser, arguments, ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("download") =>
                        profile.prepare_installed_browser_download(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Browser, arguments, ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("upload") =>
                        profile.prepare_installed_browser_upload(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Browser, arguments, ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("screenshot") =>
                        profile.prepare_installed_browser_screenshot(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Browser, arguments, ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("interact") =>
                        profile.prepare_installed_browser_interact(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Desktop, arguments, ..
                    } if mode == InstalledTransport::AuthenticatedHttp
                        && matches!(arguments.get("action").and_then(serde_json::Value::as_str), Some("open_uri" | "launch_application")) =>
                        profile.prepare_installed_association(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Desktop, arguments, ..
                    } if mode == InstalledTransport::AuthenticatedHttp
                        && matches!(arguments.get("action").and_then(serde_json::Value::as_str), Some("open_path" | "reveal_path")) =>
                        profile.prepare_installed_path(arguments, fingerprint, aliases),
                    InstalledRequest::Call { tool: InstalledTool::Compose, arguments, .. } =>
                        profile.prepare_installed_compose(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Computer, arguments, ..
                    } if matches!(arguments.get("action").and_then(serde_json::Value::as_str), Some("status" | "batch" | "displays" | "stop" | "approve_app" | "revoke_app")) =>
                        profile.prepare_installed_computer_status(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Inspect, arguments, ..
                    } if matches!(arguments.get("action").and_then(serde_json::Value::as_str), Some("diagnostics" | "symbol" | "trace" | "impact" | "related" | "architecture" | "audit" | "hover" | "references" | "definition" | "implementation")) =>
                        profile.prepare_installed_inspect(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Validate, arguments, ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("http") =>
                        profile.prepare_installed_http_probe(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Validate, arguments, ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("checks") =>
                        profile.prepare_installed_checks(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Validate, arguments, ..
                    } => profile.prepare_installed_diagnostics(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Process,
                        arguments,
                        ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("read") =>
                        profile.prepare_installed_process_read(
                            arguments, fingerprint, aliases, mode.connector(),
                        ),
                    InstalledRequest::Call {
                        tool: InstalledTool::Process,
                        arguments,
                        ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("write") =>
                        profile.prepare_installed_process_write(
                            arguments, fingerprint, aliases, mode.connector(),
                        ),
                    InstalledRequest::Call {
                        tool: InstalledTool::Process,
                        arguments,
                        ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("start") =>
                        profile.prepare_installed_process_start(
                            arguments, fingerprint, aliases, mode.connector(),
                        ),
                    InstalledRequest::Call {
                        tool: InstalledTool::Process,
                        arguments,
                        ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("stop") =>
                        profile.prepare_installed_process_stop(
                            arguments, fingerprint, aliases, mode.connector(),
                        ),
                    InstalledRequest::Call {
                        tool: InstalledTool::Process,
                        arguments,
                        ..
                    } => profile.prepare_installed_process_list(
                        arguments, fingerprint, aliases, mode.connector(),
                    ),
                    InstalledRequest::Call {
                        tool: InstalledTool::Snapshot,
                        arguments,
                    } => profile.prepare_installed_snapshot(
                        arguments, fingerprint, aliases, mode.connector(),
                    ),
                    InstalledRequest::Call {
                        tool: InstalledTool::Search, arguments, ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("semantic") =>
                        profile.prepare_installed_inspect(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Search,
                        arguments,
                        ..
                    } => profile.prepare_search(
                        &arguments,
                        fingerprint,
                        &aliases,
                        mode.connector(),
                        bound_installed_text_search,
                    ),
                    InstalledRequest::Call {
                        tool: InstalledTool::Edit, arguments, ..
                    } => profile.prepare_installed_edit(arguments, fingerprint, aliases, mode.connector()),
                    InstalledRequest::Call {
                        tool: InstalledTool::Publish,
                        arguments,
                        ..
                    } if matches!(arguments.get("action").and_then(serde_json::Value::as_str), Some("draft_pr" | "commit" | "push")) =>
                        profile.prepare_installed_review(arguments, fingerprint, aliases, mode.connector()),
                    InstalledRequest::Call {
                        tool: InstalledTool::Changes,
                        arguments,
                        ..
                    } if matches!(arguments.get("action").and_then(serde_json::Value::as_str), Some("checkpoint" | "diff" | "tidy_plan" | "tidy_run" | "restore")) =>
                        profile.prepare_installed_review(arguments, fingerprint, aliases, mode.connector()),
                    InstalledRequest::Call {
                        tool: InstalledTool::Changes,
                        arguments,
                        ..
                    } => profile.prepare_installed_replay(
                        arguments, fingerprint, aliases, mode.connector(),
                    ),
                    InstalledRequest::Call {
                        tool: InstalledTool::Work,
                        arguments,
                        ..
                    } if matches!(arguments.get("action").and_then(serde_json::Value::as_str), Some("goal_status" | "goal_pause" | "goal_stop" | "goal_resume" | "goal_update")) => profile.prepare_goal_control(
                        &arguments, fingerprint, aliases, mode.connector(),
                    ),
                    InstalledRequest::Call {
                        tool: InstalledTool::Work,
                        arguments,
                        ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("result") =>
                        profile.prepare_installed_result(arguments, fingerprint, aliases, mode.connector()),
                    InstalledRequest::Call {
                        tool: InstalledTool::Work,
                        arguments,
                        ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("status") =>
                        profile.prepare_installed_status(arguments, fingerprint, aliases, mode.connector()),
                    InstalledRequest::Call {
                        tool: InstalledTool::Work,
                        arguments,
                        ..
                    } if matches!(arguments.get("action").and_then(serde_json::Value::as_str), Some("finish" | "complete")) =>
                        profile.prepare_installed_finish(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Work,
                        arguments,
                        ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("stop") =>
                        profile.prepare_installed_stop(arguments, fingerprint, aliases, mode == InstalledTransport::DashboardWorkStop),
                    InstalledRequest::Call {
                        tool: InstalledTool::Work,
                        arguments,
                        ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("cancel") =>
                        profile.prepare_installed_cancel(arguments, fingerprint, aliases, mode == InstalledTransport::DashboardWorkCancel),
                    InstalledRequest::Call {
                        tool: InstalledTool::Work,
                        arguments,
                        ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("begin") =>
                        profile.prepare_installed_begin(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Work,
                        arguments,
                        ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("plan") =>
                        profile.prepare_installed_plan(arguments, fingerprint, aliases),
                    InstalledRequest::Call {
                        tool: InstalledTool::Work,
                        arguments,
                        ..
                    } if arguments.get("action").and_then(serde_json::Value::as_str) == Some("context") =>
                        profile.prepare_installed_context(arguments, fingerprint, aliases, mode.connector()),
                    InstalledRequest::Call {
                        tool: InstalledTool::Work,
                        arguments,
                        ..
                    } => profile.prepare_work_history(
                        &arguments, fingerprint, aliases, mode.connector(),
                    ),
                    InstalledRequest::Resource { uri } => Ok(InstalledAction::Complete(
                        profile.read_installed_resource(&uri, fingerprint, &aliases),
                    )),
                    _ => Err("NATIVE_ACTION_OWNER_UNAVAILABLE"),
                }
            };
            prepare().unwrap_or_else(|code| InstalledAction::Complete(Err(code)))
        },
    )
}

// Only the private one-action Search process installs this limit, after its
// matched Go. Never modify a persistent server, the transport or other tools.
// Four concurrent collectors may each retain a 16 MiB listing, an 8 MiB
// admitted file, its UTF-16 scratch and an allocator arena; leave headroom
// for line indexes and bounded results, not unbounded regex backtracking.
#[cfg(target_os = "linux")]
fn bound_installed_text_search() -> Result<(), &'static str> {
    const CAP: libc::rlim_t = 768 * 1024 * 1024;
    const UNAVAILABLE: &str = "NATIVE_SEARCH_BUDGET_UNAVAILABLE";
    let mut bounds = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: all operations concern this process only, with a live rlimit
    // of the expected layout. Tighten both limits, never lift an inherited cap.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_AS, &mut bounds) != 0 {
            return Err(UNAVAILABLE);
        }
        let ceiling = CAP.min(bounds.rlim_cur).min(bounds.rlim_max);
        bounds.rlim_cur = ceiling;
        bounds.rlim_max = ceiling;
        if libc::setrlimit(libc::RLIMIT_AS, &bounds) != 0
            || libc::getrlimit(libc::RLIMIT_AS, &mut bounds) != 0
            || bounds.rlim_cur != ceiling
            || bounds.rlim_max != ceiling
        {
            return Err(UNAVAILABLE);
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn installed_prepared_read(
    profile: relai_mcp::live_read::LiveReadProfile,
    aliases: std::collections::BTreeSet<String>,
    effect: relai_mcp::live_read::PreparedReadEffect,
    connector: bool,
) -> relai_mcp::installed_action_protocol::InstalledPreparedAction {
    use relai_mcp::installed_action_protocol::{
        InstalledPreparedAction, InstalledPreparedScope, WorkPhase,
    };
    let scope = InstalledPreparedScope {
        workspace_alias: effect.workspace().to_owned(),
        work_id: effect.work_id().map(str::to_owned),
        work_phase: if effect.work_id().is_none() {
            WorkPhase::Independent
        } else if effect.is_terminal_reference() {
            WorkPhase::Terminal
        } else {
            WorkPhase::Active
        },
        clear_revision: effect.clear_revision(),
    };
    InstalledPreparedAction {
        scope,
        execute: Box::new(move |request_id, started| {
            // The protocol has already validated this UUID and matched Go
            // to it. The parent holds the corresponding durable Work claim
            // until the final response and child close have been verified.
            profile
                .execute_installed_prepared_read(effect, &aliases, request_id, &mut || started.started())
                .and_then(|response| installed_read_body(response, connector))
        }),
    }
}

#[cfg(target_os = "linux")]
fn installed_read_body(
    mut response: serde_json::Value,
    connector: bool,
) -> relai_mcp::installed_action_protocol::ActionResult {
    // Native Read's direct stdio contract already returns its MCP envelope.
    // The installed host's common tool/Compose caller takes only the action
    // body; sending the envelope there would bury an action error or its link.
    let failed = response
        .get("isError")
        .and_then(serde_json::Value::as_bool)
        .ok_or("NATIVE_READ_RESPONSE_UNAVAILABLE")?;
    let mut body = response
        .get_mut("structuredContent")
        .map(serde_json::Value::take)
        .ok_or("NATIVE_READ_RESPONSE_UNAVAILABLE")?;
    if body.get("ok").and_then(serde_json::Value::as_bool) != Some(!failed) {
        return Err("NATIVE_READ_RESPONSE_UNAVAILABLE");
    }
    if connector {
        // Match the existing connector's top-level Read projection. Keep
        // real skips, false/zero facts, and every field of admitted items;
        // stdio retains the ordinary uncompressed body.
        body.as_object_mut()
            .ok_or("NATIVE_READ_RESPONSE_UNAVAILABLE")?
            .retain(|key, value| {
                (!value.is_null() || matches!(key.as_str(), "exitCode" | "terminationConfirmed"))
                    && !value.as_array().is_some_and(Vec::is_empty)
            });
    }
    Ok(body)
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn installed_scope_unwraps_only_consistent_canonical_tool_bodies() {
    use serde_json::json;
    for ok in [true, false] {
        let body = json!({"ok":ok,"workspace":"project","items":[]});
        assert_eq!(
            installed_read_body(json!({"isError":!ok,"structuredContent":body}), false),
            Ok(body.clone())
        );
        assert!(installed_read_body(json!({"isError":ok,"structuredContent":body}), false).is_err());
    }
    assert!(installed_read_body(json!({"isError":false,"value":{"items":[]}}), false).is_err());
}

fn main() -> std::process::ExitCode {
    #[cfg(all(windows, feature = "desktop-clipboard-launcher-worker"))]
    {
        let mut args = std::env::args_os().skip(1);
        if args.next().is_some_and(|arg| arg == "--desktop-clipboard-verify-launcher") {
            // Quiet failure: stderr is not authorized until the checker
            // proves that it is separate from both borrowed control streams.
            return if args.next().is_none() && relai_mcp::verify_clipboard_launcher().is_ok() {
                std::process::ExitCode::SUCCESS
            } else {
                std::process::ExitCode::FAILURE
            };
        }
    }
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(problem) => {
            eprintln!("Rel.AI local MCP: {problem}");
            std::process::ExitCode::FAILURE
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        eprintln!("Rel.AI local MCP is unsupported on this platform.");
        std::process::ExitCode::from(69)
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn installed_connector_read_omits_only_empty_top_level_fields() {
    use serde_json::json;
    let body = json!({
        "ok":true, "items":[{"files":[],"content":"","truncated":false}],
        "skipped":[], "requestedCount":1, "returnedCount":1, "nullable":null
    });
    let response = json!({"isError":false,"structuredContent":body});
    assert_eq!(installed_read_body(response.clone(), false), Ok(body.clone()));
    let connector = installed_read_body(response, true).unwrap();
    assert_eq!(connector["items"], body["items"]);
    assert_eq!(connector["returnedCount"], 1);
    assert!(connector.get("skipped").is_none());
    assert!(connector.get("nullable").is_none());
    let skipped = json!({"ok":false, "items":[], "skipped":[{"path":"x","reason":"binary-looking file"}],
        "returnedCount":0});
    let connector = installed_read_body(json!({"isError":true,"structuredContent":skipped}), true)
        .unwrap();
    assert_eq!(connector["skipped"], skipped["skipped"]);
    assert_eq!(connector["returnedCount"], 0);
    assert!(connector.get("items").is_none());
}
