use std::{
    env,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[test]
#[ignore = "needs pinned Chromium, ordinary retained Task Info product graph/child, and runnable 1.3.0"]
fn real_retained_task_plan_browser() {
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
        env::var_os("RELAI_RETAINED_PLAN_INFO_SERVICE")
            .expect("pin the ordinary retained Task Info product service"),
    );
    let assets = PathBuf::from(
        env::var_os("RELAI_RETAINED_PLAN_INFO_PUBLIC")
            .expect("pin the complete retained Task Info product graph"),
    );
    assert!(
        [&node, &chromium, &service, &assets]
            .into_iter()
            .all(|path| path.is_absolute())
    );
    let mut replay = Command::new(node)
        .arg(source.join("tests/retained_task_plan_browser.mjs"))
        .args([workspace, &chromium, &service, &assets])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        replay.stdin.take().unwrap(),
        "{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        relai_frontend::appearance::recipe(),
        relai_frontend::home_projects::recipe(),
        relai_frontend::technical_checks::recipe(),
        relai_frontend::workspace_catalog::recipe(),
        relai_frontend::task_list_chrome::recipe(),
        relai_frontend::retained_task_row::recipe(),
        relai_frontend::retained_task_info::recipe(),
        relai_frontend::retained_task_plan::recipe(),
    )
    .unwrap();
    let result = replay.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let marker = String::from_utf8(result.stdout).unwrap();
    let expected = if env::var_os("RELAI_RETAINED_PLAN_PRODUCT_PUBLIC").is_some() {
        "retained-task-plan-normal-browser: genuine retained Plan, exact disclosure and fallback, and previous panels verified"
    } else {
        "retained-task-plan-browser: genuine recorded checklists, original disclosure and focus, and retained availability verified"
    };
    assert_eq!(marker.trim(), expected);
    println!("{}", marker.trim());
}
