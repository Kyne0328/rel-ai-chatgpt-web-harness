#![cfg(target_os = "linux")]
#[path = "../src/release_dashboard/folder_add_intent.rs"]
mod folder_add_intent;
#[path = "../src/release_dashboard/folder_approval.rs"]
mod folder_approval;
#[path = "../src/release_dashboard/folder_selection_pin.rs"]
mod folder_selection_pin;

use folder_add_intent::{AddProjectError, AddProjectIntent};
use folder_approval::{NativeFolderResult, VerifiedDashboardSession};
use folder_selection_pin::DirectoryPinnedAdd;
use relai_rust::normal_config::{
    ConfigLocation,
    dashboard_workspace::{
        ApprovedWorkspaceSources, DashboardWorkspaceUpsert, WorkspaceUpsertErrorKind,
    },
};
use serde_json::{Value, json};
use std::{env, fs, os::unix::fs::symlink, path::Path, process::Command, time::Instant};

#[test]
fn actual_config_publication_owned_copy() {
    // Case runs in a fresh process with a private HOME and an explicit
    // current-v7 config. The production config path is never consulted.
    if let Some(case) = env::var_os("RELAI_OWNED_ADD_CASE") {
        child(case.to_str().unwrap());
        return;
    }
    let parent = tempfile::Builder::new()
        .prefix("relai-folder-save-proof-")
        .tempdir()
        .unwrap();
    let exe = env::current_exe().unwrap();
    for mode in [
        "success",
        "replaced-leaf",
        "swapped-parent",
        "link-substitution",
        "no-owner",
        "collision",
        "busy",
        "wrong-request-path",
        "expired",
    ] {
        let root = parent.path().join(mode);
        fs::create_dir(&root).unwrap();
        let output = Command::new(&exe)
            .env_clear()
            .env("HOME", &root)
            .env("REL_AI_MCP_CONFIG", root.join("config.json"))
            .env("RELAI_OWNED_ADD_CASE", mode)
            .arg("--exact")
            .arg("actual_config_publication_owned_copy")
            .arg("--nocapture")
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{mode}: {:?} {:?}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        println!(
            "{mode}: {}",
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .find(|line| line.starts_with("confirmed:"))
                .unwrap()
        );
    }
}

fn child(mode: &str) {
    let root = env::current_dir().unwrap();
    let config = root.join("config.json");
    assert_eq!(env::var_os("HOME").as_deref(), Some(root.as_os_str()));
    assert_eq!(
        env::var_os("REL_AI_MCP_CONFIG").as_deref(),
        Some(config.as_os_str())
    );
    assert!(
        root.parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("relai-folder-save-proof-")
    );
    assert_eq!(root.file_name().unwrap().to_str(), Some(mode));
    let src = root.join("chosen-parent/deliberate choice");
    fs::create_dir_all(&src).unwrap();
    let unchanged = src.join("unopened fixture.txt");
    fs::write(&unchanged, b"private fixture content\n").unwrap();
    let mut original = json!({"version":7,"workspaces":{}});
    if mode == "collision" {
        original["workspaces"]["new-folder"] = json!({"path":root.join("elsewhere")});
    }
    let original = serde_json::to_vec_pretty(&original).unwrap();
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&config)
        .unwrap();
    std::io::Write::write_all(&mut f, &original).unwrap();
    drop(f);
    let profile = ConfigLocation::from_process().unwrap();
    assert_eq!(profile.config_path(), config);
    let body = |p: &Path| {
        serde_json::to_vec(&json!({
            "action":"upsert","mode":"create","alias":"new-folder","originalAlias":"new-folder",
            "path":p,"sourcePaths":[p],"enforceUniquePath":true,
        }))
        .unwrap()
    };
    let bytes = body(&src);
    let parsed = || DashboardWorkspaceUpsert::parse(&bytes).unwrap();
    let no_change = || {
        assert_eq!(fs::read(&config).unwrap(), original);
        assert!(!root.join("config.json.bak").exists());
        assert_eq!(
            fs::read_dir(&root)
                .unwrap()
                .map(Result::unwrap)
                .filter(|f| f.file_name().to_string_lossy().contains(".invalid-"))
                .count(),
            0
        );
    };
    if mode == "no-owner" {
        let err = profile
            .dashboard_workspace_upsert(&parsed(), &ApprovedWorkspaceSources::default())
            .unwrap_err();
        assert_eq!(err.kind, WorkspaceUpsertErrorKind::Scope);
        no_change();
        println!("confirmed: ordinary endpoint cannot authorize a path");
        return;
    }
    let mut approval = DirectoryPinnedAdd::new([21; 16]);
    let now = Instant::now();
    let owner = VerifiedDashboardSession::from_verified_digest([22; 32]);
    let ticket = approval.begin_add(owner, now).unwrap();
    assert!(ticket.serial() > 0);
    assert_eq!(
        approval
            .complete_from_private_picker(ticket, owner, NativeFolderResult::Accepted(&src), now)
            .unwrap()
            .as_deref(),
        src.to_str()
    );
    let take = |lane: &mut DirectoryPinnedAdd| {
        lane.take_current(
            AddProjectIntent::parse(&bytes).unwrap(),
            owner,
            &[],
            &root,
            now,
        )
    };
    if mode == "expired" {
        approval.expire(now + std::time::Duration::from_secs(45));
        assert!(matches!(
            approval.take_current(
                AddProjectIntent::parse(&bytes).unwrap(),
                owner,
                &[],
                &root,
                now + std::time::Duration::from_secs(46)
            ),
            Err(AddProjectError::NoCurrentChoice)
        ));
        no_change();
        println!("confirmed: expired owner choice did not leave a write path");
        return;
    }
    let (plan, pin) = take(&mut approval).unwrap();
    let row = plan.into_metadata();
    assert_eq!(row.alias, "new-folder");
    assert_eq!(row.path, src.to_str().unwrap());
    assert_eq!(row.source_paths, [row.path]);
    assert!(matches!(
        take(&mut approval),
        Err(AddProjectError::NoCurrentChoice)
    ));

    // These occur after the owner grant/plan but before the locked write.
    let parent = src.parent().unwrap();
    match mode {
        "replaced-leaf" => {
            fs::rename(&src, root.join("displaced-leaf")).unwrap();
            fs::create_dir(&src).unwrap();
        }
        "swapped-parent" => {
            fs::rename(parent, root.join("displaced-parent")).unwrap();
            fs::create_dir(parent).unwrap();
            fs::rename(root.join("displaced-parent/deliberate choice"), &src).unwrap();
        }
        "link-substitution" => {
            fs::rename(parent, root.join("displaced-parent")).unwrap();
            symlink(root.join("displaced-parent"), parent).unwrap();
        }
        _ => {}
    }
    let held = (mode == "busy").then(|| {
        let dir = fs::File::open(&root).unwrap();
        dir.try_lock().unwrap();
        dir
    });
    let request = if mode == "wrong-request-path" {
        let other = root.join("other");
        fs::create_dir(&other).unwrap();
        DashboardWorkspaceUpsert::parse(&body(&other)).unwrap()
    } else {
        parsed()
    };
    let result = profile.dashboard_workspace_create_pinned(&request, pin);
    drop(held);
    if mode == "success" {
        let saved = result.unwrap();
        assert_eq!(saved.workspace().path, src.to_str().unwrap());
        let current: Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
        assert_eq!(current["workspaces"]["new-folder"]["path"], json!(&src));
        assert_eq!(fs::read(root.join("config.json.bak")).unwrap(), original);
        assert_eq!(fs::read(unchanged).unwrap(), b"private fixture content\n");
        println!("confirmed: one metadata row and the expected backup; no project edits");
    } else {
        let err = result.unwrap_err();
        assert_eq!(
            err.kind,
            match mode {
                "collision" => WorkspaceUpsertErrorKind::Conflict,
                "busy" => WorkspaceUpsertErrorKind::Busy,
                _ => WorkspaceUpsertErrorKind::Scope,
            }
        );
        no_change();
        println!("confirmed: no config or backup publication");
    }
}
