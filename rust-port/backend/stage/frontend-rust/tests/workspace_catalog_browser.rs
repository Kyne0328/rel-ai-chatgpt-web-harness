use std::{
    env,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[test]
#[ignore = "needs pinned Chromium, ordinary Technical product graph/child, and runnable 1.3.0"]
fn real_workspace_catalog_browser() {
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
        env::var_os("RELAI_WORKSPACE_CATALOG_TECHNICAL_SERVICE")
            .expect("pin the ordinary Technical Checks product service"),
    );
    let assets = PathBuf::from(
        env::var_os("RELAI_WORKSPACE_CATALOG_TECHNICAL_PUBLIC")
            .expect("pin the complete Technical Checks product graph"),
    );
    assert!(
        [&node, &chromium, &service, &assets]
            .into_iter()
            .all(|path| path.is_absolute())
    );
    let mut replay = Command::new(node)
        .arg(source.join("tests/workspace_catalog_browser.mjs"))
        .args([workspace, &chromium, &service, &assets])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        replay.stdin.take().unwrap(),
        "{}\n{}\n{}\n{}",
        relai_frontend::appearance::recipe(),
        relai_frontend::home_projects::recipe(),
        relai_frontend::technical_checks::recipe(),
        relai_frontend::workspace_catalog::recipe(),
    )
    .unwrap();
    let result = replay.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let marker = String::from_utf8(result.stdout).unwrap();
    let tag = if env::var("RELAI_WORKSPACE_CATALOG_NORMAL_LAUNCH").as_deref() == Ok("1") {
        "workspace-catalog-normal-browser"
    } else if env::var_os("RELAI_WORKSPACE_CATALOG_PRODUCT_PUBLIC").is_some() {
        "workspace-catalog-product-browser"
    } else {
        "workspace-catalog-browser"
    };
    assert_eq!(
        marker.trim(),
        format!(
            "{tag}: genuine project count/order, selected focus, layout, and fallback verified"
        )
    );
    println!("{}", marker.trim());
}
