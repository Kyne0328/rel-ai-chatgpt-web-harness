#[cfg(unix)]
use relai_rust::native_setup_start::{FixtureSetupPort, NativeSetupStart};
use relai_rust::{config, http, repo_read::ReadGrant};
use std::{
    env,
    error::Error,
    fs,
    net::{Ipv4Addr, SocketAddrV4},
    path::PathBuf,
};
use tokio::net::TcpListener;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let first = PathBuf::from(
        args.next()
            .ok_or("Usage: relai-rust-http-preview <config.json> [port]; or, on Unix, --setup-profile <private-directory> [port]")?,
    );
    #[cfg(unix)]
    let setup_mode = first == std::path::Path::new("--setup-profile");
    #[cfg(not(unix))]
    let setup_mode = false;
    let fixture = if setup_mode {
        PathBuf::from(
            args.next()
                .ok_or("Specify a private setup fixture directory.")?,
        )
    } else {
        first
    };
    let port_arg = args.next();
    #[cfg(unix)]
    let setup_port = setup_mode
        .then(|| FixtureSetupPort::from_arg(port_arg.as_deref()))
        .transpose()?;
    let ordinary_port = (!setup_mode)
        .then(|| {
            port_arg
                .as_ref()
                .and_then(|value| value.to_str())
                .unwrap_or("0")
                .parse::<u16>()
        })
        .transpose()?;
    if args.next().is_some() {
        return Err("Unexpected argument.".into());
    }
    let token = env::var("RELAI_PREVIEW_HTTP_TOKEN")
        .map_err(|_| "Set RELAI_PREVIEW_HTTP_TOKEN before starting.")?;
    let scoped_spec = match (
        env::var("RELAI_PREVIEW_HTTP_READ_TOKEN"),
        env::var("RELAI_PREVIEW_HTTP_READ_WORKSPACE"),
        env::var("RELAI_PREVIEW_HTTP_READ_PATHS"),
    ) {
        (
            Err(env::VarError::NotPresent),
            Err(env::VarError::NotPresent),
            Err(env::VarError::NotPresent),
        ) => None,
        (Ok(read_token), Ok(alias), Ok(paths)) => {
            let paths = serde_json::from_str(&paths).map_err(|_| "Invalid HTTP read paths.")?;
            Some((read_token, alias, paths))
        }
        _ => return Err("Set all three HTTP read grant variables, or none.".into()),
    };
    #[cfg(unix)]
    let setup = if let Some(port) = setup_port {
        let bearer = env::var("RELAI_PREVIEW_HTTP_SETUP_TOKEN")
            .map_err(|_| "Set a distinct private setup bearer before starting.")?;
        Some(NativeSetupStart::prepare(
            &fixture,
            port,
            bearer,
            &token,
            scoped_spec.as_ref().map(|(t, _, _)| t.as_str()),
        )?)
    } else {
        None
    };
    let ordinary_config = || -> Result<_, Box<dyn Error>> {
        let home = env::home_dir().ok_or("Cannot determine home directory")?;
        Ok(config::normalize(
            &serde_json::from_reader(fs::File::open(&fixture)?)?,
            &home,
            &env::current_dir()?,
        )?)
    };
    let preflight = |cfg: &serde_json::Value| -> Result<_, &'static str> {
        match scoped_spec {
            Some((token, alias, paths)) => Ok(Some((token, ReadGrant::new(cfg, &alias, paths)?))),
            None => Ok(None),
        }
    };
    let bind_ordinary = || async {
        let port = ordinary_port.ok_or("Missing ordinary preview port.")?;
        let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)).await?;
        let addr = listener.local_addr()?;
        Ok::<_, Box<dyn Error>>((listener, addr))
    };
    #[cfg(unix)]
    let (cfg, scoped_read, listener, addr, setup) = match setup {
        Some(start) => {
            let (config, read, configured) = start.start_config(preflight)?;
            let (listener, addr, setup) = configured.bind().await?;
            (config, read, listener, addr, Some(setup))
        }
        None => {
            let config = ordinary_config()?;
            let read = preflight(&config)?;
            let (listener, addr) = bind_ordinary().await?;
            (config, read, listener, addr, None)
        }
    };
    #[cfg(not(unix))]
    let (cfg, scoped_read, listener, addr) = {
        let config = ordinary_config()?;
        let read = preflight(&config)?;
        let (listener, addr) = bind_ordinary().await?;
        (config, read, listener, addr)
    };
    let app = http::preview_router(cfg, token, addr.port(), scoped_read)?;
    #[cfg(unix)]
    let app = match setup {
        Some(setup) => app.merge(setup.routes(addr.port())),
        None => app,
    };
    println!("Listening on {addr}");
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
