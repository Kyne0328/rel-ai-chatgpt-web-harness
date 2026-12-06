#[cfg(unix)]
#[tokio::main(flavor = "current_thread")]
async fn main() -> std::process::ExitCode {
    use std::process::ExitCode;
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => {
            eprintln!("Private desktop fixture summary could not be started.");
            ExitCode::FAILURE
        }
    }
}
#[cfg(unix)]
async fn run() -> std::io::Result<()> {
    use relai_rust::native_fixture_start::NativeSummaryStart;
    use std::{env, io};
    let invalid = || {
        io::Error::other(
            "Specify --summary-root <absolute-private-fixture> [port] and a dedicated summary bearer.",
        )
    };
    let mut args = env::args_os().skip(1);
    if args.next().and_then(|v| v.into_string().ok()).as_deref() != Some("--summary-root") {
        return Err(invalid());
    }
    let root = args.next().ok_or_else(invalid)?;
    let port = match args.next() {
        None => 0,
        Some(v) => v
            .to_str()
            .and_then(|v| v.parse::<u16>().ok())
            .ok_or_else(invalid)?,
    };
    if args.next().is_some()
        || [
            "RELAI_PREVIEW_HTTP_TOKEN",
            "RELAI_PREVIEW_HTTP_SETUP_TOKEN",
            "RELAI_PREVIEW_REGISTRY_SETUP_TOKEN",
            "RELAI_PREVIEW_HTTP_READ_TOKEN",
            "RELAI_PREVIEW_HTTP_READ_WORKSPACE",
            "RELAI_PREVIEW_HTTP_READ_PATHS",
            "RELAI_PREVIEW_READ_WORKSPACE",
            "RELAI_PREVIEW_READ_PATHS",
        ]
        .iter()
        .any(|key| env::var_os(key).is_some())
    {
        return Err(invalid());
    }
    let start = NativeSummaryStart::prepare(
        root.as_ref(),
        env::var("RELAI_PREVIEW_SUMMARY_TOKEN").map_err(|_| invalid())?,
        port,
    )?;
    let (listener, router, address) = start.bind().await?;
    println!("Listening on {address}");
    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
}
#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("The private desktop fixture summary is not supported on this platform.");
    std::process::ExitCode::FAILURE
}
