//! Explicit local-only preparation of the bundled known v3 fixture.
#[cfg(unix)]
fn main() {
    let mut arguments = std::env::args_os().skip(1);
    if arguments.next().as_deref() != Some(std::ffi::OsStr::new("prepare"))
        || arguments.next().is_some()
    {
        eprintln!("explicit_synthetic_history_sample_prepare_required");
        std::process::exit(2);
    }
    let output = std::env::current_dir()
        .map_err(|_| "fresh_private_history_prepare_fixture_required")
        .and_then(|root| relai_rust::history_sample_prepare::prepare_sample(&root));
    match output {
        Ok(receipt) => println!("{receipt}"),
        Err(reason) => {
            eprintln!("{reason}");
            std::process::exit(1);
        }
    }
}

#[cfg(not(unix))]
fn main() {
    eprintln!("synthetic_history_sample_prepare_unavailable");
    std::process::exit(2);
}
