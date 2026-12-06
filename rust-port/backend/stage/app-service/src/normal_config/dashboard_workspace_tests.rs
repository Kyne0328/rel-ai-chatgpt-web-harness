use super::*;
use crate::normal_config::Lock;
use std::{fs, path::PathBuf, process::Command};

fn location(root: &Path) -> ConfigLocation {
    ConfigLocation::from_parts(
        root.into(),
        root.into(),
        None,
        Some(root.join("runtime").into()),
    )
    .unwrap()
}

fn modal(body: &Value) -> Result<DashboardWorkspaceUpsert, DashboardWorkspaceError> {
    DashboardWorkspaceUpsert::parse(&serde_json::to_vec(body).unwrap())
}

#[test]
fn refusal_is_atomic_without_owner_selection_and_cannot_rebind_existing_workspace() {
    let root = tempfile::tempdir().unwrap();
    let config = location(root.path());
    let primary = root.path().join("owned-existing-project");
    let extra = root.path().join("existing-source");
    let not_admitted = root.path().join("not-selected");
    let directory = root.path().join(".rel-ai-mcp");
    fs::create_dir(&directory).unwrap();
    let seed = serde_json::to_vec(&json!({
        "version": 7,
        "workspaces":{"Same":{"path":primary,"sourcePaths":[primary,extra]}},
    }))
    .unwrap();
    fs::write(config.config_path(), &seed).unwrap();
    let unapproved = ApprovedWorkspaceSources::default();
    let create = modal(&json!({"mode":"create","alias":"New","path":not_admitted})).unwrap();
    assert_eq!(
        config
            .dashboard_workspace_upsert(&create, &unapproved)
            .unwrap_err()
            .kind,
        WorkspaceUpsertErrorKind::Scope
    );
    let approved =
        ApprovedWorkspaceSources::from_owner_selection([not_admitted.to_str().unwrap().to_owned()])
            .unwrap();
    for request in [
        json!({"mode":"update","alias":"Same","path":not_admitted}),
        json!({"mode":"update","alias":"Same","path":primary,"sourcePaths":[primary,not_admitted]}),
        json!({"mode":"update","alias":"Same","path":primary,"sourcePaths":[primary,extra.join(".")]}),
    ] {
        let request = modal(&request).unwrap();
        assert_eq!(
            config
                .dashboard_workspace_upsert(&request, &approved)
                .unwrap_err()
                .kind,
            WorkspaceUpsertErrorKind::Scope
        );
    }
    for request in [
        json!({"action":"delete","mode":"update","alias":"Same"}),
        json!({"action":"project_access","mode":"update","alias":"Same"}),
        json!({"mode":"update","alias":"New","originalAlias":"Same","path":primary}),
        json!({"mode":"update","alias":"Same","path":primary,"workspaceConfig":{"repoSlug":"x"}}),
        json!({"mode":"update","alias":"Same","path":"/tmp/project/../"}),
        json!({"mode":"update","alias":"Same","path":"relative"}),
        json!({"mode":"update","alias":"Same","path":"/owned-path\u{0}control"}),
    ] {
        assert!(modal(&request).is_err());
    }
    for bytes in [
        br#"{"mode":"create","\u006dode":"update","alias":"Same"}"#.as_slice(),
        br#"{"mode":"update","alias":"Same","sourcePaths":[true]}"#,
        br#"{"mode":"update","alias":"Same","sourcePaths":[],"sourcePaths":null}"#,
    ] {
        assert!(DashboardWorkspaceUpsert::parse(bytes).is_err());
    }
    assert!(DashboardWorkspaceUpsert::parse(&vec![b' '; MAX_WORKSPACE_UPSERT_BODY + 1]).is_err());

    let pinned = config.directory(false).unwrap();
    let lock = Lock::take(&pinned).unwrap();
    assert_eq!(
        config
            .dashboard_workspace_upsert(&create, &approved)
            .unwrap_err()
            .kind,
        WorkspaceUpsertErrorKind::Busy
    );
    assert_eq!(
        config
            .workspace_add("CLI", not_admitted.to_str().unwrap())
            .unwrap_err()
            .kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(fs::read(config.config_path()).unwrap(), seed);
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
    drop(lock);

    let saved = config
        .dashboard_workspace_upsert(&create, &approved)
        .unwrap();
    assert_eq!(saved.workspace().alias, "New");
    assert_eq!(
        saved.to_json()["config"]["workspaces"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(fs::read(directory.join("config.json.bak")).unwrap(), seed);
    assert_eq!(
        config.read().unwrap()["workspaces"]["Same"]["path"],
        json!(primary)
    );
    for path in [primary, extra, not_admitted, root.path().join("runtime")] {
        assert!(!path.exists());
    }
}

#[test]
fn authorized_create_cannot_initialize_a_missing_config_or_follow_redirected_state() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("explicit-project-spelling");
    let request = modal(&json!({"mode":"create","alias":"New","path":path})).unwrap();
    let approved =
        ApprovedWorkspaceSources::from_owner_selection([path.to_str().unwrap().into()]).unwrap();
    let config = location(root.path());
    assert_eq!(
        config
            .dashboard_workspace_upsert(&request, &approved)
            .unwrap_err()
            .kind,
        WorkspaceUpsertErrorKind::Storage
    );
    assert!(!root.path().join(".rel-ai-mcp").exists());
    let unrelated = root.path().join("unrelated");
    fs::create_dir(&unrelated).unwrap();
    std::os::unix::fs::symlink(&unrelated, root.path().join(".rel-ai-mcp")).unwrap();
    assert_eq!(
        config
            .dashboard_workspace_upsert(&request, &approved)
            .unwrap_err()
            .kind,
        WorkspaceUpsertErrorKind::Storage
    );
    assert_eq!(fs::read_dir(unrelated).unwrap().count(), 0);
}

#[test]
#[ignore = "requires pinned 1.3.0 checkout, Node dependencies, and loopback"]
fn compares_exact_released_dashboard_route_and_restart() {
    let root = tempfile::tempdir().unwrap();
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let node = std::env::var_os("RELAI_1_3_0_NODE").map_or_else(
        || crate_dir.join("../.toolchain/node-v26.8.2-linux-x64/bin/node"),
        PathBuf::from,
    );
    assert!(node.is_absolute());
    let release = Command::new(node)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("TMPDIR", root.path())
        .arg(crate_dir.join("replay-normal-dashboard-workspace.mjs"))
        .output()
        .unwrap();
    assert!(
        release.status.success(),
        "{}",
        String::from_utf8_lossy(&release.stderr)
    );
    let data = String::from_utf8(release.stdout)
        .unwrap()
        .replace("${OWNER_FIXTURE}", root.path().to_str().unwrap());
    let data: Value = serde_json::from_str(&data).unwrap();
    let config = location(root.path());
    let directory = config.config_path().parent().unwrap();
    fs::create_dir(directory).unwrap();
    fs::write(config.config_path(), data["seed"].as_str().unwrap()).unwrap();
    let approved = ApprovedWorkspaceSources::from_owner_selection(source_list(
        &json!({"sourcePaths": data["ownerApproved"]}),
    ))
    .unwrap();
    let backup = directory.join("config.json.bak");
    for case in data["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let existing = fs::read(config.config_path()).unwrap();
        let backup_before = fs::read(&backup).ok();
        let outcome = modal(&case["body"])
            .and_then(|request| config.dashboard_workspace_upsert(&request, &approved));
        if let Some(expected) = case["error"].as_str() {
            assert_eq!(outcome.unwrap_err().to_string(), expected, "{name}");
            assert_eq!(fs::read(config.config_path()).unwrap(), existing, "{name}");
            assert_eq!(fs::read(&backup).ok(), backup_before, "{name}");
        } else {
            assert_eq!(outcome.unwrap().to_json(), case["reply"], "{name}");
            assert_eq!(
                location(root.path()).read().unwrap(),
                case["saved"],
                "{name}"
            );
            assert_eq!(fs::read(&backup).unwrap(), existing, "{name}");
        }
    }
    assert!(!root.path().join("owned-projects-not-opened").exists());
    assert!(!root.path().join("runtime").exists());
}
