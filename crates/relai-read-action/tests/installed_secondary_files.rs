#![cfg(target_os = "linux")]

use relai_read_action::{call_installed_descriptor_files, installed_secondary_suffix};
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Seek, SeekFrom},
};

const READ_ONLY: &str =
    "Secondary source folders are read-only context. Edit files in the primary repository only.";

#[test]
fn pinned_aliases_never_cross_roots_and_keep_stock_guidance_and_order() {
    let t = tempfile::tempdir().unwrap();
    let mut opened = Vec::new();
    for (i, bytes) in [
        b"primary".as_slice(),
        b"source two\nsecond\r\n",
        b"source three",
    ]
    .into_iter()
    .enumerate()
    {
        let p = t.path().join(format!("physical-{i}"));
        fs::write(&p, bytes).unwrap();
        opened.push(File::open(p).unwrap());
    }
    opened[1].seek(SeekFrom::Start(14)).unwrap();
    let (p, s, t) = ("a.txt", "source:2/a.txt", "source:3/a.txt");
    let files = BTreeMap::from([
        (p.to_owned(), (&opened[0], 1000)),
        (s.to_owned(), (&opened[1], 1000)),
        (t.to_owned(), (&opened[2], 1000)),
    ]);
    for mode in ["full", "compact", "none"] {
        let args = json!({"workspace":"demo","paths":[t,p,s],"ranges":[{"path":s,"startLine":2,"endLine":2}],
            "guidanceMode":mode,"maxBytes":1000});
        let ans =
            call_installed_descriptor_files("demo", args.as_object().unwrap(), &files).unwrap();
        let body = &ans["structuredContent"];
        assert_eq!(ans["isError"], false);
        assert_eq!(body["returnedCount"], 3);
        for (i, (label, body_text)) in [(t, "source three"), (p, "primary"), (s, "second\r\n")]
            .into_iter()
            .enumerate()
        {
            let row = &body["items"][i];
            assert_eq!(row["path"], label);
            assert_eq!(row["content"], body_text);
            if i != 1 {
                assert!(row.get("writeGuidance").is_none());
                assert_eq!(
                    row.get("writeHint").and_then(|s| s.as_str()),
                    (mode != "none").then_some(READ_ONLY)
                );
            } else if mode == "full" {
                assert_eq!(row["writeGuidance"]["tool"], "relai_edit");
            }
        }
    }
    assert_eq!(opened[1].stream_position().unwrap(), 14);
    for unknown in ["a.txt", "source:4/a.txt", "source:02/a.txt"] {
        let single = BTreeMap::from([(s.to_owned(), (&opened[1], 1000))]);
        let req =
            json!({"workspace":"demo","paths":[unknown],"maxBytes":1000,"guidanceMode":"none"});
        assert!(
            call_installed_descriptor_files("demo", req.as_object().unwrap(), &single).is_err()
        );
    }
}

#[test]
fn installed_syntax_and_physical_limits_remain_narrow() {
    assert_eq!(
        installed_secondary_suffix("source:2/a/B-1.txt"),
        Some("a/B-1.txt")
    );
    assert_eq!(installed_secondary_suffix("source:1000/z"), Some("z"));
    for bad in [
        "a.txt",
        "Source:2/a",
        "source:1/a",
        "source:1001/a",
        "source:02/a",
        "source:+2/a",
        "source:2/a/../b",
        "source:2//abs",
        "source:2/.env",
        "source:2/w/secrets/x",
        "source:2/hidden.key",
        "source:2/name with spaces",
        "source:2/α",
        "source:2/outer/source:2/file",
        "source:2/a/b/c/d/e/f/g/h/i",
        "source:2/.codex/foo",
    ] {
        assert!(installed_secondary_suffix(bad).is_none(), "{bad}");
    }
    assert!(installed_secondary_suffix(&format!("source:2/{}", "a".repeat(129))).is_none());
    let seg = "a".repeat(127);
    let longest = format!("{seg}/{seg}/{seg}/{seg}x");
    assert_eq!(longest.len(), 512);
    assert!(installed_secondary_suffix(&format!("source:2/{longest}")).is_some());
    assert!(installed_secondary_suffix(&format!("source:2/{longest}x")).is_none());
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("data");
    fs::write(&p, vec![b'x'; 16 * 1024 + 1]).unwrap();
    let file = File::open(&p).unwrap();
    let n = "source:2/x";
    let files = BTreeMap::from([(n.to_owned(), (&file, 16 * 1024))]);
    let args = json!({"workspace":"demo","paths":[n],"maxBytes":48*1024,"guidanceMode":"none"});
    assert!(call_installed_descriptor_files("demo", args.as_object().unwrap(), &files).is_err());
    fs::write(&p, b"\0binary").unwrap();
    let result =
        call_installed_descriptor_files("demo", args.as_object().unwrap(), &files).unwrap();
    assert_eq!(
        result["structuredContent"]["skipped"],
        json!([{"path":n,"reason":"binary-looking file"}])
    );
}
