use std::{
    env,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[test]
#[ignore = "needs pinned Chromium, ordinary About product service/assets and runnable 1.3.0 source"]
fn real_preferences_appearance_browser() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = source.parent().unwrap();
    let node = env::var_os("RELAI_RELEASE_REPLAY_NODE")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(".toolchain/node-v26.8.2-linux-x64/bin/node"));
    let chromium = env::var_os("RELAI_ABOUT_CHROMIUM")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            root.parent().unwrap().join(
                "relai-rust-migration/telemetry-rust/admin-ui/target/browser-fixture/chromium",
            )
        });
    let service =
        PathBuf::from(env::var_os("RELAI_ABOUT_SERVICE").expect("pin the normal service"));
    let assets = PathBuf::from(
        env::var_os("RELAI_ABOUT_PRODUCT_PUBLIC").expect("pin the untouched About product assets"),
    );
    assert!(
        [&node, &chromium, &service, &assets]
            .into_iter()
            .all(|path| path.is_absolute())
    );
    let mut child = Command::new(node)
        .arg(source.join("tests/appearance_browser.mjs"))
        .args([root, &chromium, &service, &assets])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(relai_frontend::appearance::recipe().as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let marker = String::from_utf8(result.stdout).unwrap();
    let tag = if env::var("RELAI_APPEARANCE_NORMAL_LAUNCH").as_deref() == Ok("1") {
        "appearance-normal-browser"
    } else if env::var_os("RELAI_APPEARANCE_PRODUCT_PUBLIC").is_some() {
        "appearance-product-browser"
    } else {
        "appearance-browser"
    };
    assert_eq!(
        marker.trim(),
        format!(
            "{tag}: exact released visuals, keyboard actions, browser persistence, desktop no-bridge behavior, and original fallback verified"
        )
    );
    println!("{}", marker.trim());
}
