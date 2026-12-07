#[cfg(target_os = "linux")]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    use relai_mcp::{ReadConnection, frames, owner};
    use std::{env, io, path::Path};
    let args: Vec<_> = env::args_os().skip(1).collect();
    if matches!(args.as_slice(), [flag] if flag == "--help") {
        println!("relai-mcp --stdio --config <absolute-config>");
        return Ok(());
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
    #[cfg(target_os = "linux")]
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(problem) => {
            eprintln!("Rel.AI local MCP: {problem}");
            std::process::ExitCode::FAILURE
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        eprintln!("Rel.AI local MCP is currently supported on Linux.");
        std::process::ExitCode::from(69)
    }
}
