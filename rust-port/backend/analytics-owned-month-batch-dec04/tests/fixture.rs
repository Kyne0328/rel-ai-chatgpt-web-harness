use relai_analytics_private_child::Reader;
use rustix::fs::{Mode, OFlags, openat};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    fs::File,
    num::NonZeroU64,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Stdio},
};

#[test]
fn owned_launch() {
    let place = fs::canonicalize(std::env::var_os("ANALYTICS_FIXTURE").unwrap()).unwrap();
    let stage = Path::new(env!("CARGO_MANIFEST_DIR"))
        .canonicalize()
        .unwrap();
    assert_eq!(place.parent().unwrap(), stage);
    assert!(
        place
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("generated-")
    );
    let native = Path::new(env!("CARGO_BIN_EXE_relai-analytics-reader"));
    let direct = || {
        Command::new(native)
            .arg("--owned-child")
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap()
    };
    assert!(!direct().success()); // no inherited authority on normal invocation
    let install = place.join("install");
    let root = File::open(place.join("producer")).unwrap();
    let db = File::from(
        openat(
            &root,
            "durable-state.sqlite",
            OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::RDONLY,
            Mode::empty(),
        )
        .unwrap(),
    );
    let layout = File::open(&install).unwrap();
    let leaf = install.join("relai-analytics-reader");
    fs::copy(native, &leaf).unwrap();
    fs::set_permissions(&leaf, fs::Permissions::from_mode(0o700)).unwrap();
    let pin = Sha256::digest(fs::read(&leaf).unwrap()).into();
    assert!(Reader::verify(&layout, [0; 32]).is_err());
    let good = Reader::verify(&layout, pin).unwrap();
    assert!(
        good.read_month(&root, &db, NonZeroU64::MIN, "2026-99")
            .is_err()
    );
    let result = good
        .read_month(&root, &db, NonZeroU64::MIN, "2026-11")
        .unwrap()
        .expect("exact sustained source");
    let expanded: Value = serde_json::from_str(&result).unwrap();
    assert_eq!(
        expanded,
        serde_json::from_slice::<Value>(&fs::read(place.join("expected.json")).unwrap()).unwrap()
    );
    assert!(!result.contains("FIXTURE-PROJECT-NOT-PUBLIC"));
    let wrong = File::open(place.join("expected.json")).unwrap();
    assert!(
        good.read_month(&root, &wrong, NonZeroU64::MIN, "2026-11")
            .unwrap()
            .is_none()
    );
    fs::set_permissions(&leaf, fs::Permissions::from_mode(0o720)).unwrap();
    assert!(
        good.read_month(&root, &db, NonZeroU64::MIN, "2026-11")
            .is_err()
    );
    assert!(Reader::verify(&layout, pin).is_err());
    let retired = install.join("retired");
    fs::rename(&leaf, &retired).unwrap();
    std::os::unix::fs::symlink(&retired, &leaf).unwrap();
    assert!(Reader::verify(&layout, pin).is_err());
}

#[test]
fn owned_ordered_batch() {
    use relai_analytics_private_child::OrderedMonthBatch;
    let place = fs::canonicalize(std::env::var_os("ANALYTICS_FIXTURE").unwrap()).unwrap();
    let stage = Path::new(env!("CARGO_MANIFEST_DIR"))
        .canonicalize()
        .unwrap();
    assert_eq!(place.parent().unwrap(), stage);
    assert!(
        place
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("generated-")
    );
    let scenario: Value =
        serde_json::from_slice(&fs::read(place.join("case.json")).unwrap()).unwrap();
    let native = Path::new(env!("CARGO_BIN_EXE_relai-analytics-reader"));
    assert!(
        !Command::new(native)
            .arg("--owned-child-batch")
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    );
    let install = place.join("batchInstall");
    if !install.exists() {
        fs::create_dir(&install).unwrap();
    }
    let leaf = install.join("relai-analytics-reader");
    if !leaf.exists() {
        fs::copy(native, &leaf).unwrap();
        fs::set_permissions(&leaf, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let dir = scenario["dir"].as_str().unwrap();
    assert!(matches!(dir, "producer" | "rollback"));
    let root = File::open(place.join(dir)).unwrap();
    let db = File::from(
        openat(
            &root,
            "durable-state.sqlite",
            OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::RDONLY,
            Mode::empty(),
        )
        .unwrap(),
    );
    let executable = File::open(&install).unwrap();
    let good =
        Reader::verify(&executable, Sha256::digest(fs::read(&leaf).unwrap()).into()).unwrap();
    let id = NonZeroU64::new(99).unwrap();
    let selected = scenario["months"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect::<Vec<_>>();
    let reply = good.read_months(&root, &db, id, &selected).unwrap();
    if scenario["snapshot"].is_null() {
        assert_eq!(reply, OrderedMonthBatch::Unavailable);
    } else {
        let OrderedMonthBatch::Complete(models) = reply else {
            panic!("unexpected batch denial")
        };
        let output = models
            .iter()
            .map(|s| serde_json::from_str::<Value>(s).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(output, scenario["snapshot"].as_array().unwrap().clone());
        assert_eq!(
            output
                .iter()
                .map(|v| v["month"].as_str().unwrap())
                .collect::<Vec<_>>(),
            selected
        );
        assert!(!models.concat().contains("FIXTURE-PROJECT-NOT-PUBLIC"));
        let expected = output.iter().find(|x| x["month"] == "2026-11");
        if let Some(expected) = expected {
            let previous = good.read_month(&root, &db, id, "2026-11").unwrap().unwrap();
            assert_eq!(serde_json::from_str::<Value>(&previous).unwrap(), *expected);
        }
    }
    let invalid: Vec<Vec<&str>> = vec![
        vec![],
        vec!["2026-11", "2026-11"],
        vec!["2026-13"],
        vec![
            "2026-01", "2026-02", "2026-03", "2026-04", "2026-05", "2026-06", "2026-07", "2026-08",
            "2026-09",
        ],
    ];
    for months in &invalid {
        assert!(good.read_months(&root, &db, id, months).is_err());
    }
    let other = File::open(place.join("case.json")).unwrap();
    assert_eq!(
        good.read_months(&root, &other, id, &["2026-11", "2026-12"])
            .unwrap(),
        OrderedMonthBatch::Unavailable
    );
}
