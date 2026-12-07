use std::process::ExitCode;
#[cfg(unix)]
#[path = "../../../../../../crates/relai-config-doctor/src/config_doctor.rs"]
mod config_doctor;

#[cfg(unix)]
fn run(args: &[std::ffi::OsString]) -> std::io::Result<()> {
    use relai_rust::normal_config::ConfigLocation;
    use std::io;
    let config = ConfigLocation::from_process()?;
    match args {
        [action] if action == "init" => {
            config.init()?;
            println!("Created config at {}", config.config_path().display());
        }
        [action] if action == "show" => {
            println!("{}", serde_json::to_string_pretty(&config.read()?)?);
        }
        [action, add, rest @ ..] if action == "workspace" && add == "add" => {
            let mut literal = false;
            let mut values = Vec::new();
            for arg in rest {
                let arg = arg.to_string_lossy();
                match (literal, arg.as_ref()) {
                    (false, "--") => literal = true,
                    (false, "-h" | "--help") => {
                        println!(
                            "Usage: relai-mcp-config workspace add <alias> <absolute-path>\n\nAdd or update an authorized workspace."
                        );
                        return Ok(());
                    }
                    (false, value) if value.starts_with('-') && value.len() > 1 => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            format!("error: unknown option '{value}'"),
                        ));
                    }
                    _ => values.push(arg),
                }
            }
            let [alias, path] = &values[..] else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Usage: relai-mcp-config workspace add <alias> <absolute-path>",
                ));
            };
            config.workspace_add(alias, path)?;
            println!("Added workspace '{alias}' -> {path}");
        }
        [action, flag] if action == "workspace" && (flag == "-h" || flag == "--help") => {
            println!(
                "Usage: relai-mcp-config workspace add <alias> <absolute-path>\n\nManage authorized workspaces."
            );
        }
        [] => usage(config.config_path()),
        [flag] if flag == "-h" || flag == "--help" => usage(config.config_path()),
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Usage: relai-mcp-config <init|show|doctor|workspace>",
            ));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn usage(path: &std::path::Path) {
    println!(
        "Usage: relai-mcp-config <init|show|doctor|workspace>\n\nManage local Rel.AI MCP configuration.\n  init  Create the default configuration file.\n  show  Print the normalized configuration.\n  doctor  Check local configuration and directory metadata without changing files.\n  workspace add <alias> <absolute-path>  Add or update an authorized workspace.\n\nConfig path: {}",
        path.display()
    );
}

#[cfg(unix)]
fn main() -> ExitCode {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if let [action, rest @ ..] = args.as_slice()
        && action == "doctor"
    {
        return config_doctor::run(rest);
    }
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(unix))]
fn main() -> ExitCode {
    eprintln!("This Rust configuration implementation requires Unix.");
    ExitCode::from(69)
}
