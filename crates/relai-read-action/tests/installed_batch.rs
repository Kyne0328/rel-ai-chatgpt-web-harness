#![cfg(target_os = "linux")]

use relai_read_action::call_installed_descriptor_batch;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Seek, SeekFrom},
};

fn invoke(args: Value, bindings: &[(&str, &File, usize)]) -> Result<Value, &'static str> {
    let files: BTreeMap<_, _> = bindings
        .iter()
        .map(|&(name, file, cap)| (name.to_string(), (file, cap)))
        .collect();
    call_installed_descriptor_batch("demo", args.as_object().unwrap(), &files)
}

#[test]
fn mixed_window_order_and_partial_binary_are_preserved() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, data: &[u8]| {
        let p = dir.path().join(name);
        fs::write(&p, data).unwrap();
        File::open(&p).unwrap()
    };
    let raw = b"first\r\nsecond \xff\r\n";
    let mut a = write("a", raw);
    a.seek(SeekFrom::Start(4)).unwrap();
    let b = write("b", b"early\0nul\n");
    let c = write("c", b"third\nend");
    let d = write("d", b"");
    let files = [
        ("a", &a, 4000),
        ("b", &b, 4000),
        ("c", &c, 4000),
        ("d", &d, 4000),
    ];
    let result = invoke(
        json!({"workspace":"demo","paths":["c","b","a","d"],"ranges":[
        {"path":"a","startLine":2,"endLine":2},{"path":"d","startLine":3,"endLine":5}],
        "guidanceMode":"none","maxBytes":4000}),
        &files,
    )
    .unwrap();
    let s = &result["structuredContent"];
    assert_eq!(result["isError"], false);
    assert_eq!(s["partial"], true);
    assert!(s.get("truncated").is_none());
    assert_eq!(s["requestedCount"], 4);
    assert_eq!(s["returnedCount"], 3);
    assert_eq!(
        s["skipped"],
        json!([{"path":"b","reason":"binary-looking file"}])
    );
    let rows = s["items"].as_array().unwrap();
    assert_eq!(
        rows.iter()
            .map(|r| r["path"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["c", "a", "d"]
    );
    assert_eq!(rows[0]["content"], "third\nend");
    assert!(rows[0].get("lineRange").is_none());
    assert_eq!(rows[1]["content"], "second �\r\n");
    assert_eq!(rows[1]["returnedBytes"], "second �\r\n".len());
    assert_eq!(rows[1]["sha256"], format!("{:x}", Sha256::digest(raw)));
    assert_eq!(rows[1]["bytes"], raw.len());
    assert_eq!(
        rows[1]["lineRange"],
        json!({"startLine":2,"endLine":2,"totalLines":3})
    );
    assert_eq!(rows[2]["content"], "");
    assert_eq!(
        rows[2]["lineRange"],
        json!({"startLine":3,"endLine":2,"totalLines":0})
    );
    assert_eq!(a.stream_position().unwrap(), 4);
}

#[test]
fn late_nul_and_lossy_guidance_use_decoded_size_but_raw_hash() {
    let tmp = tempfile::tempdir().unwrap();
    let mut raw = vec![b'x'; 8000];
    raw.extend_from_slice(&[0, 255, 255]);
    let p = tmp.path().join("mixed");
    fs::write(&p, &raw).unwrap();
    let a = File::open(&p).unwrap();
    let q = tmp.path().join("empty");
    fs::write(&q, []).unwrap();
    let b = File::open(q).unwrap();
    let result=invoke(json!({"workspace":"demo","paths":["mixed","empty"],"maxBytes":16384,"guidanceMode":"full"}),
        &[("mixed",&a,16384),("empty",&b,16384)]).unwrap();
    let r = &result["structuredContent"]["items"][0];
    let decoded = String::from_utf8_lossy(&raw);
    assert_eq!(r["content"].as_str(), Some(decoded.as_ref()));
    assert_eq!(r["bytes"], raw.len());
    assert_eq!(r["returnedBytes"], decoded.len());
    assert_eq!(r["writeGuidance"]["fileShape"]["bytes"], decoded.len());
    assert_eq!(r["sha256"], format!("{:x}", Sha256::digest(&raw)));
}

#[test]
fn custody_limits_unavailable_siblings_and_refused_shapes_are_atomic() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("valid");
    let q = tmp.path().join("other");
    fs::write(&p, b"ok").unwrap();
    fs::write(&q, b"too large").unwrap();
    let a = File::open(&p).unwrap();
    let a2 = File::open(&p).unwrap();
    let b = File::open(&q).unwrap();
    let writable = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&q)
        .unwrap();
    let args =
        json!({"workspace":"demo","paths":["valid","other"],"maxBytes":2000,"guidanceMode":"none"});
    for (other, cap) in [(&b, 3), (&a2, 2000), (&writable, 2000), (&b, 96 * 1024 + 1)] {
        assert!(invoke(args.clone(), &[("valid", &a, 2000), ("other", other, cap)]).is_err());
    }
    let files = [("valid", &a, 2000), ("other", &b, 2000)];
    for change in [
        json!({"paths":["other","other"]}),
        json!({"paths":["other","unbound"]}),
        json!({"workspace":"other"}),
        json!({"root":"/tmp"}),
        json!({"asResource":true}),
        json!({"ranges":[{"path":"unbound","startLine":1}]}),
    ] {
        let mut v = args.clone();
        v.as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        assert!(invoke(v, &files).is_err());
    }
    fs::hard_link(&q, tmp.path().join("second-name")).unwrap();
    assert!(invoke(args, &files).is_err());
}

#[test]
fn all_binary_preserves_released_aggregate_error_and_order() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a");
    let q = dir.path().join("b");
    fs::write(&p, [0]).unwrap();
    fs::write(&q, [0]).unwrap();
    let a = File::open(p).unwrap();
    let b = File::open(q).unwrap();
    let ans = invoke(
        json!({"workspace":"demo","paths":["b","a"],"maxBytes":1000,"guidanceMode":"none"}),
        &[("a", &a, 1000), ("b", &b, 1000)],
    )
    .unwrap();
    assert_eq!(ans["isError"], true);
    assert_eq!(
        ans["structuredContent"],
        json!({"ok":false,"workspace":"demo","items":[],"skipped":[
        {"path":"b","reason":"binary-looking file"},{"path":"a","reason":"binary-looking file"}],
        "requestedCount":2,"returnedCount":0,"error":"None of the requested paths could be read. 2 path(s) were skipped."})
    );
}
