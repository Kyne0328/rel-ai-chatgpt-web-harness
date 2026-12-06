#![cfg(target_os = "linux")]
use relai_extensions_owned_managed_display::{Index, InstalledView, OwnedInventory, Owner};
use rustix::{fd::OwnedFd, fs as rx};
use serde_json::{Value, json};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::sync::atomic::{AtomicU32, Ordering};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};
static N: AtomicU32 = AtomicU32::new(0);
struct Case(PathBuf);
impl Case {
    fn new() -> Self {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("proof");
        loop {
            let path = base.join(format!(
                "case-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => {
                    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
                    return Self(path);
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => panic!("{e}"),
            }
        }
    }
    fn state(&self) -> PathBuf {
        self.0.join("state")
    }
    fn extensions(&self) -> PathBuf {
        self.state().join("extensions")
    }
    fn package(&self) -> PathBuf {
        self.extensions().join("sample-extension")
    }
    fn write_fixture(&self) -> Value {
        fs::create_dir_all(self.package()).unwrap();
        let f: Value = serde_json::from_str(include_str!("../proof/stock.json")).unwrap();
        self.write_manifest(&f["manifest"]);
        self.write_receipt(&f["receipt"]);
        fs::write(
            self.package().join("SKILL.md"),
            f["skill"].as_str().unwrap(),
        )
        .unwrap();
        f
    }
    fn write_manifest(&self, m: &Value) {
        fs::write(self.package().join("relai-extension.json"), m.to_string()).unwrap();
    }
    fn write_receipt(&self, r: &Value) {
        fs::write(self.package().join(".relai-install.json"), r.to_string()).unwrap();
    }
    fn inventory(&self) -> OwnedInventory {
        let o = Owner::default();
        let t = o.bind(dirfd(&self.state())).unwrap();
        o.inventory(&t)
    }
}
impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn dirfd(p: &Path) -> OwnedFd {
    rx::open(
        p,
        rx::OFlags::RDONLY | rx::OFlags::DIRECTORY | rx::OFlags::NOFOLLOW | rx::OFlags::CLOEXEC,
        rx::Mode::empty(),
    )
    .unwrap()
}
fn value(i: OwnedInventory) -> Value {
    serde_json::to_value(i).unwrap()
}
#[test]
fn projected_stock_fixture_exact() {
    let c = Case::new();
    let stock = c.write_fixture();
    assert_eq!(value(c.inventory()), stock["projection"]);
    assert_eq!(
        serde_json::to_value(c.inventory().installed_view()).unwrap(),
        stock["view"]
    );
    let private = "fixture-private-path";
    let r = json!({"schemaVersion":1,"localDevelopment":true,"sourceDirectory":format!("/{}",private),"managedCommands":[]});
    c.write_receipt(&r);
    let result = value(c.inventory());
    assert_eq!(result["rows"][0]["provenance"], "local_development");
    assert!(!result.to_string().contains(private));
    fs::remove_file(c.package().join(".relai-install.json")).unwrap();
    assert_eq!(value(c.inventory())["rows"][0]["provenance"], "unknown");
}
#[test]
fn absent_present_empty_and_retired_are_different() {
    let c = Case::new();
    fs::create_dir(c.state()).unwrap();
    let a = Owner::default();
    let b = Owner::default();
    let a1 = a.bind(dirfd(&c.state())).unwrap();
    assert_eq!(
        a.inventory(&a1),
        OwnedInventory::Known {
            index: Index::Absent,
            rows: vec![]
        }
    );
    assert_eq!(
        a.inventory(&a1).installed_view(),
        InstalledView::Available { entries: vec![] }
    );
    assert_eq!(b.inventory(&a1), OwnedInventory::Unavailable);
    fs::create_dir(c.extensions()).unwrap();
    assert_eq!(
        a.inventory(&a1),
        OwnedInventory::Unavailable,
        "state anchor changed since bind"
    );
    let a2 = a.bind(dirfd(&c.state())).unwrap();
    assert_eq!(a.inventory(&a1), OwnedInventory::Unavailable);
    assert_eq!(
        a.inventory(&a2),
        OwnedInventory::Known {
            index: Index::Present,
            rows: vec![]
        }
    );
    fs::rename(c.state(), c.0.join("old-state")).unwrap();
    fs::create_dir(c.state()).unwrap();
    assert_eq!(
        a.inventory(&a2),
        OwnedInventory::Unavailable,
        "old pinned inode was renamed away"
    );
    let a3 = a.bind(dirfd(&c.state())).unwrap();
    fs::write(c.0.join("foreign-file"), []).unwrap();
    assert!(
        a.bind(fs::File::open(c.0.join("foreign-file")).unwrap().into())
            .is_none()
    );
    assert_eq!(
        a.inventory(&a3),
        OwnedInventory::Unavailable,
        "a failed rebind retires prior ownership"
    );
    let a4 = a.bind(dirfd(&c.state())).unwrap();
    a.retire();
    assert_eq!(
        a.inventory(&a4).installed_view(),
        InstalledView::Unavailable
    );
}
#[test]
fn refuses_symlink_mount_surface_and_foreign_files() {
    let c = Case::new();
    c.write_fixture();
    let package = c.package();
    let root = c.extensions();
    let payload = package.join("SKILL.md");
    let foreign = c.0.join("foreign-marker");
    fs::rename(&payload, &foreign).unwrap();
    symlink(&foreign, &payload).unwrap();
    assert_eq!(c.inventory(), OwnedInventory::Unavailable);
    fs::remove_file(&payload).unwrap();
    fs::hard_link(&foreign, &payload).unwrap();
    assert_eq!(c.inventory(), OwnedInventory::Unavailable);
    fs::remove_file(&payload).unwrap();
    fs::rename(&foreign, &payload).unwrap();
    for name in ["relai-extension.json", ".relai-install.json"] {
        let target = package.join(name);
        fs::rename(&target, &foreign).unwrap();
        symlink(&foreign, &target).unwrap();
        assert_eq!(c.inventory(), OwnedInventory::Unavailable);
        fs::remove_file(&target).unwrap();
        fs::rename(&foreign, &target).unwrap();
    }
    let other = root.join("other-package");
    symlink(&package, &other).unwrap();
    assert_eq!(c.inventory(), OwnedInventory::Unavailable);
    fs::remove_file(other).unwrap();
    fs::rename(&root, &foreign).unwrap();
    symlink(&foreign, &root).unwrap();
    assert_eq!(c.inventory(), OwnedInventory::Unavailable);
    fs::remove_file(&root).unwrap();
    fs::rename(&foreign, &root).unwrap();
    fs::set_permissions(&payload, fs::Permissions::from_mode(0o666)).unwrap();
    assert_eq!(c.inventory(), OwnedInventory::Unavailable);
    fs::set_permissions(&payload, fs::Permissions::from_mode(0o600)).unwrap();
    let mut m: Value =
        serde_json::from_slice(&fs::read(package.join("relai-extension.json")).unwrap()).unwrap();
    m["files"][0]["path"] = "nested/SKILL.md".into();
    m["entrypoints"]["skill"] = "nested/SKILL.md".into();
    c.write_manifest(&m);
    fs::create_dir(&foreign).unwrap();
    fs::copy(&payload, foreign.join("SKILL.md")).unwrap();
    symlink(&foreign, package.join("nested")).unwrap();
    assert_eq!(c.inventory(), OwnedInventory::Unavailable);
    fs::remove_file(package.join("nested")).unwrap();
    fs::rename(&foreign, package.join("nested")).unwrap();
    assert_eq!(value(c.inventory())["rows"][0]["state"], "verified");
    let fifo = package.join("nested/SKILL.md");
    fs::remove_file(&fifo).unwrap();
    rx::mknodat(rx::CWD, &fifo, rx::FileType::Fifo, rx::Mode::RUSR, 0).unwrap();
    assert_eq!(c.inventory(), OwnedInventory::Unavailable);
    fs::write(root.join("stray.json"), "{}").unwrap();
    assert_eq!(c.inventory(), OwnedInventory::Unavailable);
}
#[test]
fn interrupted_generation_does_not_recover_or_emit_rows() {
    let c = Case::new();
    c.write_fixture();
    for name in [
        ".install-transaction-sample-extension.json",
        ".operation-1-f0.lock",
        ".install-uncertain-sample-extension.json",
        ".backup-sample-extension-f0",
    ] {
        let p = c.extensions().join(name);
        fs::write(&p, b"retain me").unwrap();
        assert_eq!(c.inventory(), OwnedInventory::Unavailable);
        assert_eq!(fs::read(&p).unwrap(), b"retain me");
        fs::remove_file(p).unwrap();
    }
    let dot = c.extensions().join(".bin");
    fs::create_dir(&dot).unwrap();
    fs::write(dot.join("ignore-owner"), "this is never opened").unwrap();
    assert_eq!(value(c.inventory())["rows"][0]["state"], "verified");
}
#[test]
fn checksum_malformed_receipt_and_display_privacy_fail_closed() {
    let c = Case::new();
    let fx = c.write_fixture();
    let f = c.package().join("SKILL.md");
    fs::write(&f, b"changed").unwrap();
    assert_eq!(value(c.inventory())["rows"][0]["state"], "invalid");
    assert_eq!(c.inventory().installed_view(), InstalledView::Unavailable);
    fs::write(&f, fx["skill"].as_str().unwrap()).unwrap();
    for (key, v) in [
        ("schemaVersion", json!(2)),
        ("sourceId", json!("other")),
        ("sourceDirectory", json!("/private/path")),
        ("manifestUrl", json!("file:///private/path")),
        ("installedAt", Value::Null),
        ("sourceCatalogUrl", json!("unknown field")),
    ] {
        let mut r = fx["receipt"].clone();
        r[key] = v;
        c.write_receipt(&r);
        assert_eq!(value(c.inventory())["rows"][0]["state"], "unverified");
        assert_eq!(c.inventory().installed_view(), InstalledView::Unavailable);
    }
    c.write_receipt(&fx["receipt"]);
    for (key, v) in [
        ("id", json!("other")),
        ("name", json!("/private/path")),
        ("description", json!("File:private")),
        ("description", json!("C:secret")),
        ("description", json!("non-ascii café")),
        ("homepage", Value::Null),
    ] {
        let mut m = fx["manifest"].clone();
        m[key] = v;
        c.write_manifest(&m);
        assert_eq!(c.inventory().installed_view(), InstalledView::Unavailable);
        assert!(!value(c.inventory()).to_string().contains("private"));
    }
    let mut m = fx["manifest"].clone();
    m["files"][0]["path"] = "../outside".into();
    c.write_manifest(&m);
    assert_eq!(value(c.inventory())["rows"][0]["state"], "invalid");
    fs::write(c.package().join("relai-extension.json"), "{").unwrap();
    assert_eq!(value(c.inventory())["rows"][0]["state"], "invalid");
}
#[test]
fn readiness_without_execution_and_unsupported_managed() {
    let c = Case::new();
    let f = c.write_fixture();
    let mut m = f["manifest"].clone();
    m["kind"] = "cli".into();
    m["entrypoints"]["command"] = "fixture-util".into();
    m["requires"]["commands"] = json!(["fixture-util"]);
    m["permissions"] = json!(["command.execute"]);
    c.write_manifest(&m);
    let r = value(c.inventory());
    assert_eq!(r["rows"][0]["kind"], "cli");
    assert_eq!(r["rows"][0]["readiness"], "unverified");
    assert!(!r.to_string().contains("fixture-util"));
    assert_eq!(
        serde_json::to_value(c.inventory().installed_view()).unwrap()["entries"][0]["kind"],
        "cli"
    );
    m["requires"]["platforms"] = json!(["win32"]);
    c.write_manifest(&m);
    assert_eq!(value(c.inventory())["rows"][0]["readiness"], "needs_setup");
    m["install"] = json!({"type":"binary","artifacts":[]});
    c.write_manifest(&m);
    assert_eq!(value(c.inventory())["rows"][0]["state"], "unverified");
    assert_eq!(c.inventory().installed_view(), InstalledView::Unavailable);
    let mut m = f["manifest"].clone();
    m["compatibility"]["relai"] = ">=1 <2 || ^3".into();
    c.write_manifest(&m);
    assert_eq!(value(c.inventory())["rows"][0]["readiness"], "unverified");
    assert!(matches!(
        c.inventory().installed_view(),
        InstalledView::Available { .. }
    ));
}

fn managed_cases() -> Vec<Value> {
    serde_json::from_str(include_str!("../proof/managed.json")).unwrap()
}
fn managed_file(c: &Case, f: &Value) -> PathBuf {
    let package = c.extensions().join(f["manifest"]["id"].as_str().unwrap());
    fs::create_dir_all(&package).unwrap();
    fs::write(package.join("SKILL.md"), f["skill"].as_str().unwrap()).unwrap();
    fs::write(
        package.join("relai-extension.json"),
        f["manifest"].to_string(),
    )
    .unwrap();
    fs::write(
        package.join(".relai-install.json"),
        f["receipt"].to_string(),
    )
    .unwrap();
    package
}
#[test]
fn managed_installed_card_matches_both_release_readiness_outcomes() {
    for f in managed_cases() {
        let c = Case::new();
        let p = managed_file(&c, &f);
        // Bad-to-open or absent runtime artifacts do not affect package identity.
        rx::mknodat(
            rx::CWD,
            &p.join(".tool"),
            rx::FileType::Fifo,
            rx::Mode::RUSR,
            0,
        )
        .unwrap();
        let bin = c.extensions().join(".bin");
        fs::create_dir(&bin).unwrap();
        fs::write(bin.join("untrusted.relai-owner.json"), "MUST NEVER OPEN").unwrap();
        assert_eq!(
            f["releaseEvidence"],
            json!({"withoutCommands":"needs_setup","withCommands":"ready"})
        );
        let observed = value(c.inventory());
        assert_eq!(observed["rows"][0]["readiness"], "unverified");
        let wire = serde_json::to_value(c.inventory().installed_view()).unwrap();
        assert_eq!(wire, f["view"]);
        for s in [&observed, &wire].map(Value::to_string) {
            for command in f["manifest"]["requires"]["commands"].as_array().unwrap() {
                assert!(!s.contains(command.as_str().unwrap()));
            }
            for raw in [
                "https://",
                "PRIVATE-MANIFEST",
                "sha256",
                "commands",
                "MUST NEVER OPEN",
            ] {
                assert!(!s.contains(raw));
            }
        }
    }
}

#[test]
fn managed_receipt_completed_publication_only() {
    let f = &managed_cases()[3];
    let c = Case::new();
    let p = managed_file(&c, f);
    let receipt = p.join(".relai-install.json");
    fs::remove_file(&receipt).unwrap();
    assert_eq!(c.inventory().installed_view(), InstalledView::Unavailable);
    fs::write(&receipt, f["receipt"].to_string()).unwrap();
    for key in [
        "managedCommands",
        "installedAt",
        "manifestUrl",
        "sourceId",
        "repositoryUrl",
        "catalogUrl",
    ] {
        let mut r = f["receipt"].clone();
        r.as_object_mut().unwrap().remove(key);
        fs::write(&receipt, r.to_string()).unwrap();
        assert_eq!(
            c.inventory().installed_view(),
            InstalledView::Unavailable,
            "missing {key}"
        );
    }
    for (key, v) in [
        ("installedAt", json!("2026-02-30T12:30:00.000Z")),
        ("installedAt", json!("2026-10-04T12:30:00Z")),
        ("installedAt", json!("2026-10-04T25:30:00.000Z")),
        ("installedAt", json!("2026-10-04T12:30:60.000Z")),
        ("managedCommands", json!(["not-required"])),
        (
            "managedCommands",
            json!(["fixture-db-tool", "fixture-db-tool"]),
        ),
        ("managedCommands", json!([null])),
        ("managedCommands", json!(["/outside/fixture-db-tool"])),
        (
            "manifestUrl",
            json!("https://fixture.invalid/private?key=never"),
        ),
        ("sourceId", json!("unexpected")),
    ] {
        let mut r = f["receipt"].clone();
        r[key] = v;
        fs::write(&receipt, r.to_string()).unwrap();
        assert_eq!(
            c.inventory().installed_view(),
            InstalledView::Unavailable,
            "malformed {key}"
        );
    }
    let mut r = f["receipt"].clone();
    r["managedCommands"] = json!([]);
    fs::write(&receipt, r.to_string()).unwrap();
    assert_eq!(value(c.inventory())["rows"][0]["readiness"], "unverified");
    for name in [
        ".install-fixture-db-abcdef",
        ".install-transaction-fixture-db.json",
        ".install-uncertain-fixture-db.json",
        ".operation-1-a.lock",
    ] {
        let marker = c.extensions().join(name);
        fs::write(&marker, "do not recover me").unwrap();
        assert_eq!(c.inventory().installed_view(), InstalledView::Unavailable);
        assert_eq!(fs::read_to_string(&marker).unwrap(), "do not recover me");
        fs::remove_file(marker).unwrap();
    }
    fs::remove_file(&receipt).unwrap();
    let outside = c.0.join("not-metadata");
    fs::write(&outside, r.to_string()).unwrap();
    symlink(&outside, &receipt).unwrap();
    assert_eq!(c.inventory(), OwnedInventory::Unavailable);
    fs::remove_file(&receipt).unwrap();
    fs::write(&receipt, r.to_string()).unwrap();
    fs::write(p.join("SKILL.md"), "modified").unwrap();
    assert_eq!(c.inventory().installed_view(), InstalledView::Unavailable);
}

#[test]
fn invalid_managed_artifact_shapes_never_lead_to_visible_card() {
    let cases = managed_cases();
    for (i, mutations) in [
        (
            0,
            vec![
                ("/install/artifacts/0/sha256", json!("x".repeat(64))),
                ("/install/artifacts/0/url", json!("file:///private/tool")),
                ("/install/artifacts/0/arch", json!("x86")),
                ("/install/artifacts/0/platform", json!("freebsd")),
                ("/install/artifacts", json!([])),
                ("/install/type", json!("script")),
                (
                    "/install/artifacts",
                    json!(vec![&cases[0]["manifest"]["install"]["artifacts"][0]; 2]),
                ),
                ("/entrypoints/command", json!("other")),
                ("/compatibility/relai", json!("not-a-version")),
            ],
        ),
        (
            1,
            vec![
                (
                    "/install/artifacts/0/commands/0/path",
                    json!("../relai-bundle-fixture"),
                ),
                (
                    "/install/artifacts/0/commands/0/path",
                    json!("bin/other-utility"),
                ),
                ("/install/artifacts/0/commands/0/command", json!("bash")),
                (
                    "/install/artifacts/0/commands/0/command",
                    json!("relai-bundle-helper"),
                ),
                ("/install/artifacts/0/commands", json!([])),
            ],
        ),
        (
            2,
            vec![
                ("/install/artifacts/0/subdir", json!("linux-aarch64")),
                (
                    "/install/artifacts/0/lockUrl",
                    json!("http://unsafe.invalid/lock"),
                ),
                ("/install/artifacts/0/lockSha256", json!("a")),
                (
                    "/install/artifacts/0/commands/0/path",
                    json!("/private/binary"),
                ),
            ],
        ),
    ] {
        let f = &cases[i];
        let c = Case::new();
        let p = managed_file(&c, f);
        for (ptr, replacement) in mutations {
            let mut m = f["manifest"].clone();
            *m.pointer_mut(ptr).unwrap() = replacement;
            fs::write(p.join("relai-extension.json"), m.to_string()).unwrap();
            assert_eq!(
                c.inventory().installed_view(),
                InstalledView::Unavailable,
                "{i}: {ptr}"
            );
        }
    }
    let f = &cases[1];
    let c = Case::new();
    let p = managed_file(&c, f);
    let mut m = f["manifest"].clone();
    let mut second = m["install"]["artifacts"][0].clone();
    second["arch"] = "arm64".into();
    second["commands"].as_array_mut().unwrap().pop();
    m["install"]["artifacts"]
        .as_array_mut()
        .unwrap()
        .push(second);
    fs::write(p.join("relai-extension.json"), m.to_string()).unwrap();
    assert_eq!(
        c.inventory().installed_view(),
        InstalledView::Unavailable,
        "bundle targets disagree on command set"
    );
}
