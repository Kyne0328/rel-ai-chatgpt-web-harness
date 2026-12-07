#![cfg(unix)]

use relai_config_domain::ConfigLocation;
use serde_json::json;
use std::{
    fs::{self, Permissions},
    io,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::Path,
};

fn fixture() -> (tempfile::TempDir, ConfigLocation) {
    let dir = tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let root = dir.path().to_owned();
    let config = ConfigLocation::from_parts(
        root.clone(),
        root.clone(),
        Some("isolated.json".into()),
        Some(root.join("state").into_os_string()),
    )
    .unwrap();
    fs::create_dir(root.join("state")).unwrap();
    (dir, config)
}

fn file(path: &Path, contents: &[u8]) {
    fs::write(path, contents).unwrap();
    fs::set_permissions(path, Permissions::from_mode(0o600)).unwrap();
}

fn stamp(path: &Path) -> (u64, u32, i64, i64, Vec<u8>) {
    let meta = fs::metadata(path).unwrap();
    (
        meta.ino(),
        meta.mode(),
        meta.mtime(),
        meta.mtime_nsec(),
        fs::read(path).unwrap(),
    )
}

#[test]
fn legacy_reports_in_memory_and_never_rewrites_or_reads_backup() {
    let (root, config) = fixture();
    let root = root.path();
    let project = root.join("workspace");
    fs::create_dir(&project).unwrap();
    let primary = root.join("isolated.json");
    let backup = root.join("isolated.json.bak");
    file(
        &primary,
        json!({"version":6, "workspaces":{"Synthetic private label":{"path":project}}})
            .to_string()
            .as_bytes(),
    );
    file(&backup, b"synthetic backup canary");
    let before = (
        stamp(&primary),
        stamp(&backup),
        fs::read_dir(root).unwrap().count(),
    );
    let report = config.doctor().unwrap();
    assert_eq!(report["checks"]["config"], "legacy");
    assert_eq!(report["checks"]["mutationSafety"], "not_checked");
    assert_eq!(
        report["workspaces"],
        json!([{"ok":true,"workspaceIndex":1}])
    );
    assert_eq!(report["findings"][0]["code"], "config_legacy");
    assert!(!report.to_string().contains("Synthetic private label"));
    assert!(!report.to_string().contains(root.to_str().unwrap()));
    assert_eq!(
        (
            stamp(&primary),
            stamp(&backup),
            fs::read_dir(root).unwrap().count()
        ),
        before
    );
}

#[test]
fn malformed_or_redirected_primary_never_recovers_even_with_valid_backup() {
    let (root, config) = fixture();
    let root = root.path();
    let primary = root.join("isolated.json");
    let backup = root.join("isolated.json.bak");
    file(&backup, br#"{"version":7,"workspaces":{}}"#);
    let saved_backup = stamp(&backup);
    assert_eq!(config.doctor().unwrap()["checks"]["config"], "missing");
    assert!(!primary.exists());

    file(&primary, b"not valid data");
    let malformed = stamp(&primary);
    assert_eq!(
        config.doctor().unwrap_err().to_string(),
        "Invalid primary configuration."
    );
    assert_eq!(stamp(&primary), malformed);

    fs::remove_file(&primary).unwrap();
    symlink(&backup, &primary).unwrap();
    assert_eq!(
        config.doctor().unwrap_err().raw_os_error(),
        Some(libc::ELOOP)
    );
    assert!(fs::symlink_metadata(&primary).unwrap().is_symlink());
    assert_eq!(stamp(&backup), saved_backup);

    fs::remove_file(&primary).unwrap();
    fs::hard_link(&backup, &primary).unwrap();
    assert_eq!(
        config.doctor().unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    assert_eq!(stamp(&backup), saved_backup);
    assert_eq!(fs::read_dir(root).unwrap().count(), 3);
}
