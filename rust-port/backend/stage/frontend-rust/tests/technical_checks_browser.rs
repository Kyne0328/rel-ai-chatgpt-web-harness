use std::{
    env,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[test]
#[ignore = "needs pinned Chromium, ordinary Home product assets/child, and runnable 1.3.0"]
fn real_technical_checks_browser() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace = source.parent().unwrap();
    let node = env::var_os("RELAI_RELEASE_REPLAY_NODE")
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace.join(".toolchain/node-v26.8.2-linux-x64/bin/node"));
    let chromium = env::var_os("RELAI_ABOUT_CHROMIUM")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            workspace.parent().unwrap().join(
                "relai-rust-migration/telemetry-rust/admin-ui/target/browser-fixture/chromium",
            )
        });
    let service = PathBuf::from(
        env::var_os("RELAI_HOME_PROJECTS_SERVICE").expect("pin the ordinary Home product service"),
    );
    let assets = PathBuf::from(
        env::var_os("RELAI_HOME_PROJECTS_PRODUCT_PUBLIC")
            .expect("pin the complete Home asset graph"),
    );
    assert!(
        [&node, &chromium, &service, &assets]
            .into_iter()
            .all(|path| path.is_absolute())
    );
    let mut replay = Command::new(node)
        .arg(source.join("tests/technical_checks_browser.mjs"))
        .args([workspace, &chromium, &service, &assets])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        replay.stdin.take().unwrap(),
        "{}\n{}\n{}",
        relai_frontend::appearance::recipe(),
        relai_frontend::home_projects::recipe(),
        relai_frontend::technical_checks::recipe(),
    )
    .unwrap();
    let result = replay.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let marker = String::from_utf8(result.stdout).unwrap();
    let tag = if env::var("RELAI_TECHNICAL_CHECKS_NORMAL_LAUNCH").as_deref() == Ok("1") {
        "technical-checks-normal-browser"
    } else if env::var_os("RELAI_TECHNICAL_CHECKS_PRODUCT_PUBLIC").is_some() {
        "technical-checks-product-browser"
    } else {
        "technical-checks-browser"
    };
    assert_eq!(
        marker.trim(),
        format!(
            "{tag}: real Not run/Unavailable, exact disclosure visuals, native keys, workspace scoping, and fallback verified"
        )
    );
    println!("{}", marker.trim());
}
