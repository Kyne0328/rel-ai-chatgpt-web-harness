#![cfg(target_os = "linux")]

use relai_read_action::call_admitted_directory;
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    os::unix::fs::symlink,
};

fn skipped_reason<'a>(result: &'a Value, name: &str) -> Option<&'a str> {
    result["items"][0]["skipped"]
        .as_array()?
        .iter()
        .find(|s| s["path"] == name)?["reason"]
        .as_str()
}

#[test]
fn installed_directory_uses_selected_fd_and_stock_directory_relative_policy() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("child");
    fs::create_dir(&root).unwrap();
    // Policy belongs to the selected directory, not its parent or descendants.
    fs::write(tmp.path().join(".relaiignore"), "from-parent.md\n").unwrap();
    for dir in [".codex", ".agents/skills", "node_modules", "part", ".Kube"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    for name in [
        ".codex/readme.md",
        ".agents/skills/secret-sentinel.txt",
        "node_modules/generated.md",
        "part/junk.tmp",
        "part/keep.txt",
        ".Kube/hidden.md",
        "from-parent.md",
        "twice.txt",
        "drop-�",
        "policy-file",
        "Ä.md",
    ] {
        fs::write(
            root.join(name),
            "fixture content must not appear in listing",
        )
        .unwrap();
    }
    fs::write(root.join("part/.relaiignore"), "keep.txt\n").unwrap();
    fs::write(
        root.join(".relaiignore"),
        b"*.tmp # applied recursively\n/drop-\xff\r\n",
    )
    .unwrap();
    fs::write(root.join("blob.unknown"), [1, 0, 2]).unwrap();
    fs::write(root.join("known.txt"), [1, 0, 2]).unwrap();
    symlink(tmp.path(), root.join("link")).unwrap();
    symlink(tmp.path(), root.join(".env")).unwrap();
    let f = File::open(&root).unwrap();
    let result = call_admitted_directory(
        "demo",
        "src/docs",
        &f,
        1000,
        &["././twice.txt".to_owned(), "./policy-file".to_owned()],
    )
    .unwrap();
    assert_eq!(result["ok"], true);
    assert_eq!(result["skipped"], json!([]));
    assert_eq!(result["requestedCount"], 1);
    assert!(result.get("truncated").is_none());
    let rows = result["items"][0]["files"].as_array().unwrap();
    for name in [
        ".codex/readme.md",
        "from-parent.md",
        "part/keep.txt",
        "known.txt",
        "Ä.md",
    ] {
        assert!(rows.contains(&json!(format!("src/docs/{name}"))));
    }
    for (name, reason) in [
        (".Kube", "blocked sensitive path"),
        (".env", "blocked sensitive path"),
        (".agents/skills", "excluded by context policy"),
        ("twice.txt", "excluded by context policy"),
        ("drop-�", "excluded by context policy"),
        ("part/junk.tmp", "excluded by context policy"),
        ("policy-file", "excluded by context policy"),
        ("node_modules", "excluded generated/cache folder"),
        ("blob.unknown", "binary-looking file"),
        ("link", "symlink skipped"),
    ] {
        assert_eq!(
            skipped_reason(&result, &format!("src/docs/{name}")),
            Some(reason)
        );
    }
    let wire = result.to_string();
    for excluded in [
        "hidden.md",
        "secret-sentinel.txt",
        "generated.md",
        "fixture content",
        "content must not appear",
    ] {
        assert!(!wire.contains(excluded));
    }
}

#[test]
fn count_at_limit_and_empty_directory_match_stock() {
    let tmp = tempfile::tempdir().unwrap();
    let f = File::open(tmp.path()).unwrap();
    let body = call_admitted_directory("demo", "docs", &f, 1, &[]).unwrap();
    assert_eq!(
        body,
        json!({"ok":true,"workspace":"demo","items":[{
        "type":"directory","path":"docs","fileCount":0,"files":[],"skipped":[],"truncated":false
    }],"skipped":[],"requestedCount":1,"returnedCount":1})
    );
    fs::write(tmp.path().join("a"), "first").unwrap();
    fs::write(tmp.path().join("z.bin"), [0]).unwrap();
    let body = call_admitted_directory("demo", "docs", &f, 1, &[]).unwrap();
    assert_eq!(body["truncated"], true);
    assert_eq!(
        body["items"][0],
        json!({"type":"directory","path":"docs","fileCount":1,
        "files":["docs/a"],"skipped":[],"truncated":true})
    );
}

#[test]
fn rejects_non_directory_root_label_invalid_policy_ties_and_unavailable_identity() {
    use rustix::fs::{Mode, OFlags, open};
    let tmp = tempfile::tempdir().unwrap();
    let f = File::open(tmp.path()).unwrap();
    let a = tmp.path().join("a");
    fs::write(&a, "safe").unwrap();
    let regular = File::open(&a).unwrap();
    let path_only: File = open(tmp.path(), OFlags::PATH | OFlags::DIRECTORY, Mode::empty())
        .unwrap()
        .into();
    for bad in [&regular, &path_only] {
        assert!(call_admitted_directory("demo", "docs", bad, 4, &[]).is_err());
    }
    for label in [".", "..", "/docs", "one/../docs", "source:2/docs", ".codex"] {
        assert!(call_admitted_directory("demo", label, &f, 2, &[]).is_err());
    }
    assert!(call_admitted_directory("demo", "docs", &f, 1001, &[]).is_err());
    assert!(call_admitted_directory("demo", "docs", &f, 1, &["x".repeat(513)]).is_err());
    symlink(&a, tmp.path().join(".relaiignore")).unwrap();
    assert!(call_admitted_directory("demo", "docs", &f, 8, &[]).is_err());
    fs::remove_file(tmp.path().join(".relaiignore")).unwrap();
    fs::hard_link(&a, tmp.path().join("hard.txt")).unwrap();
    assert!(call_admitted_directory("demo", "docs", &f, 8, &[]).is_err());
    fs::remove_file(tmp.path().join("hard.txt")).unwrap();
    fs::write(tmp.path().join("é"), "a").unwrap();
    fs::write(tmp.path().join("e\u{301}"), "b").unwrap();
    assert!(call_admitted_directory("demo", "docs", &f, 8, &[]).is_err());
}
