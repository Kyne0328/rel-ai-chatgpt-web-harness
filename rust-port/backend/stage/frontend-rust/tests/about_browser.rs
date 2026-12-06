use relai_frontend::{
    about::{About, Application},
    about_route,
};
use std::{
    env,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[test]
#[ignore = "needs offline Chromium, built normal service, and pinned 1.3.0 runnable source"]
fn actual_settings_about_browser_attachment() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace = source.parent().unwrap();
    let node = env::var_os("RELAI_RELEASE_REPLAY_NODE")
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace.join(".toolchain/node-v26.8.2-linux-x64/bin/node"));
    let chrome = env::var_os("RELAI_ABOUT_CHROMIUM").map_or_else(
        || {
            workspace.parent().unwrap().join(
                "relai-rust-migration/telemetry-rust/admin-ui/target/browser-fixture/chromium",
            )
        },
        PathBuf::from,
    );
    let service = env::var_os("RELAI_ABOUT_SERVICE")
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace.join("rust-port/target/debug/relai-service"));
    assert!(node.is_absolute() && chrome.is_absolute() && service.is_absolute());
    let data = about_route::recipe(About {
        application: Application {
            name: "Rel.AI MCP",
            version: "1.3.0",
            developer_name: "Kyne",
            developer_username: "Kyne0328",
            developer_profile_url: "https://github.com/Kyne0328",
            repository_url: "https://github.com/Kyne0328/rel-ai-chatgpt-web-harness",
            license: "Apache-2.0",
        },
        ..About::default()
    })
    .unwrap();
    let mut replay = Command::new(node)
        .arg(source.join("tests/about_browser.mjs"))
        .args([workspace, &chrome, &service])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    replay
        .stdin
        .take()
        .unwrap()
        .write_all(data.as_bytes())
        .unwrap();
    let result = replay.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let tag = if env::var_os("RELAI_ABOUT_PRODUCT_PUBLIC").is_some() {
        "about-product-browser"
    } else {
        "about-browser"
    };
    let result = String::from_utf8(result.stdout).unwrap();
    assert_eq!(
        result.trim(),
        format!(
            "{tag}: original route, Rust body, CSS/pixels, navigation, gesture/reload, and fallback verified"
        )
    );
    println!("{}", result.trim());
}
