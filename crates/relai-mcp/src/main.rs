#[cfg(all(windows, feature = "desktop-tunnel-vault"))]
mod desktop_tunnel_key;

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    use relai_mcp::{ReadConnection, frames, owner};
    use std::{env, io, path::Path};
    let args: Vec<_> = env::args_os().skip(1).collect();
    #[cfg(all(windows, feature = "desktop-tunnel-vault"))]
    if matches!(args.as_slice(), [verb] if verb == "--desktop-tunnel-key") {
        return desktop_tunnel_key::serve()
            .map_err(|_| "Desktop tunnel credential unavailable.".into());
    }
    // Only the private Electron backend can receive this fixed-profile operation.
    #[cfg(feature = "desktop-window-session")]
    if let [mode, rest @ ..] = args.as_slice()
        && mode == "--desktop-window-session"
    {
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

fn main() -> std::process::ExitCode {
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
