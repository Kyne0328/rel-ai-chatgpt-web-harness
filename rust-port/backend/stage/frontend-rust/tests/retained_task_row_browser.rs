use std::{
    env,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[test]
#[ignore = "needs pinned Chromium, ordinary Tasks product graph/child, and runnable 1.3.0"]
fn real_retained_task_row_browser() {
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
        env::var_os("RELAI_RETAINED_ROW_TASKS_SERVICE")
            .expect("pin the ordinary Tasks product service"),
    );
    let assets = PathBuf::from(
        env::var_os("RELAI_RETAINED_ROW_TASKS_PUBLIC")
            .expect("pin the complete Tasks product graph"),
    );
    assert!(
        [&node, &chromium, &service, &assets]
            .into_iter()
            .all(|path| path.is_absolute())
    );
    let mut replay = Command::new(node)
        .arg(source.join("tests/retained_task_row_browser.mjs"))
        .args([workspace, &chromium, &service, &assets])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        replay.stdin.take().unwrap(),
        "{}\n{}\n{}\n{}\n{}\n{}",
        relai_frontend::appearance::recipe(),
        relai_frontend::home_projects::recipe(),
        relai_frontend::technical_checks::recipe(),
        relai_frontend::workspace_catalog::recipe(),
        relai_frontend::task_list_chrome::recipe(),
        relai_frontend::retained_task_row::recipe(),
    )
    .unwrap();
    let result = replay.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let marker = String::from_utf8(result.stdout).unwrap();
    let expected = if env::var_os("RELAI_RETAINED_ROW_PRODUCT_PUBLIC").is_some() {
        "retained-task-row-normal-browser: real retained statuses and row semantics, normal history paging, prior panels, and separate live fallback verified"
    } else {
        "retained-task-row-browser: real retained statuses, exact row semantics and selection, and live fallback verified"
    };
    assert_eq!(marker.trim(), expected);
    println!("{}", marker.trim());
}
