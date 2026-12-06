#[cfg(unix)]
#[tokio::main(flavor = "current_thread")]
async fn main() -> std::process::ExitCode {
    use std::process::ExitCode;
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => {
            eprintln!("Private workspace registry fixture could not be started.");
            ExitCode::FAILURE
        }
    }
}
#[cfg(unix)]
async fn run() -> std::io::Result<()> {
    use relai_rust::workspace_registry_http::Endpoint;
    use std::{
        env, io,
        net::{Ipv4Addr, SocketAddrV4},
    };
    let bad = || {
        io::Error::other(
            "Specify --registry-profile <private-registry-directory> [port] and a private setup bearer.",
        )
    };
    let mut args = env::args_os().skip(1);
    if args.next().and_then(|v| v.into_string().ok()).as_deref() != Some("--registry-profile") {
        return Err(bad());
    }
    let dir = args.next().ok_or_else(bad)?;
    let port = match args.next() {
        Some(v) => v
            .to_str()
            .and_then(|v| v.parse::<u16>().ok())
            .ok_or_else(bad)?,
        None => 0,
    };
    if args.next().is_some() {
        return Err(bad());
    }
    // Refuse to inherit settings from other native HTTP or stdio bearer/grant modes.
    if [
        "RELAI_PREVIEW_HTTP_TOKEN",
        "RELAI_PREVIEW_HTTP_SETUP_TOKEN",
        "RELAI_PREVIEW_HTTP_READ_TOKEN",
        "RELAI_PREVIEW_HTTP_READ_WORKSPACE",
        "RELAI_PREVIEW_HTTP_READ_PATHS",
        "RELAI_PREVIEW_READ_WORKSPACE",
        "RELAI_PREVIEW_READ_PATHS",
    ]
    .iter()
    .any(|key| env::var_os(key).is_some())
    {
        return Err(io::Error::other(
            "Other preview scopes cannot be enabled for the registry.",
        ));
    }
    let token = env::var("RELAI_PREVIEW_REGISTRY_SETUP_TOKEN").map_err(|_| bad())?;
    let endpoint = Endpoint::open(dir.as_ref(), token)?;
    let listener =
        tokio::net::TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)).await?;
    let addr = listener.local_addr()?;
    println!("Listening on {addr}");
    axum::serve(listener, endpoint.router(addr.port()))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
}
#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("The private workspace registry fixture is not supported on this platform.");
    std::process::ExitCode::FAILURE
}
