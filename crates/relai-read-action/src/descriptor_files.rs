//! The host binds display labels to independently admitted file descriptors
//! before handing the call over. Request arguments never supply a descriptor,
//! root, or grant; there is no path open or namespace fallback here.
use crate::{REFUSED, handler, ordinary};
use serde_json::{Map, Value};
use std::{collections::BTreeMap, fs::File};

/// Execute a bounded ordinary-file action over an immutable owner-supplied
/// label-to-descriptor map. The owner must retain its existing path/identity,
/// principal, scope, cancellation and post-read checks; returned bytes must
/// not be disclosed until those checks pass. This API cannot add grants.
pub fn call_descriptor_files(
    workspace: &str,
    args: &Map<String, Value>,
    files: &BTreeMap<String, &File>,
    connector: bool,
    max_file_bytes: usize,
) -> Result<Value, &'static str> {
    if files.is_empty() || files.len() > 100 || !files.keys().all(|key| ordinary(key)) {
        return Err(REFUSED);
    }
    // The shared planner validates all options, workspace identity and range
    // labels. Disable its implicit directory projection: this authority is
    // only the exact files in the map, never their enclosing directories.
    if args.contains_key("maxEntries")
        || args.get("paths").is_some_and(|p| {
            p.as_array().is_none_or(|rows| {
                rows.len() > 100
                    || rows
                        .iter()
                        .any(|v| !v.as_str().is_some_and(|name| files.contains_key(name)))
            })
        })
    {
        return Err(REFUSED);
    }
    let granted = files.keys().cloned().collect();
    // Invalid descriptor identity/mode or an exceeded physical bound is an
    // admission failure, not a partially valid batch. Do not expose siblings.
    let mut refused = false;
    let answer = handler::call(args, workspace, &granted, connector, |label| {
        let f = files.get(label).ok_or(REFUSED)?;
        relai_ordinary_read::read_descriptor_bytes(f, max_file_bytes).map_err(|_| {
            refused = true;
            REFUSED
        })
    })?;
    if refused { Err(REFUSED) } else { Ok(answer) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ReadGrant;
    use serde_json::json;
    use std::{
        fs,
        io::{Seek, SeekFrom},
    };

    #[test]
    fn descriptors_return_the_canonical_ordered_envelope_without_using_the_shared_cursor() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(
            tmp.path().join("a.md"),
            "\u{feff}first\r\nsecond 🐝\r\nthird\n",
        )
        .unwrap();
        fs::write(tmp.path().join("b.md"), "").unwrap();
        let mut a = File::open(tmp.path().join("a.md")).unwrap();
        a.seek(SeekFrom::Start(7)).unwrap();
        let b = File::open(tmp.path().join("b.md")).unwrap();
        let sources = BTreeMap::from([("a.md".into(), &a), ("b.md".into(), &b)]);
        let grant = ReadGrant::new("demo", tmp.path(), sources.keys().cloned().collect()).unwrap();
        for (args, first) in [
            (
                json!({"workspace":"demo","paths":["b.md","a.md"],"guidanceMode":"full"}),
                "",
            ),
            (
                json!({"workspace":"demo","ranges":[{"path":"a.md","startLine":2,"endLine":2},{"path":"a.md","startLine":4}],"guidanceMode":"none"}),
                "second 🐝\r\n",
            ),
        ] {
            let args = args.as_object().unwrap();
            let observed = call_descriptor_files("demo", args, &sources, false, 16384).unwrap();
            assert_eq!(observed, grant.call_files(args, false).unwrap());
            assert_eq!(observed["structuredContent"]["items"][0]["content"], first);
            assert_eq!(observed["isError"], false);
        }
        assert_eq!(a.stream_position().unwrap(), 7);
    }

    #[test]
    fn refusal_has_no_path_reopen_directory_or_partial_descriptor_fallback() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("note");
        fs::write(&p, b"secret fixture string").unwrap();
        let f = File::open(&p).unwrap();
        let rw = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&p)
            .unwrap();
        let sources = BTreeMap::from([("dir/file".into(), &f), ("second".into(), &rw)]);
        for args in [
            json!({"workspace":"demo","paths":["dir"]}),
            json!({"workspace":"demo","paths":["dir/file","second"]}),
            json!({"workspace":"demo","paths":["dir/file"],"ranges":[{"path":"other","startLine":1}]}),
            json!({"workspace":"demo","paths":["dir/file"],"asResource":true}),
            json!({"workspace":"other","paths":["dir/file"]}),
        ] {
            assert_eq!(
                call_descriptor_files("demo", args.as_object().unwrap(), &sources, false, 1024),
                Err(REFUSED)
            );
        }
        assert_eq!(
            call_descriptor_files(
                "demo",
                json!({"workspace":"demo","paths":["dir/file"]})
                    .as_object()
                    .unwrap(),
                &sources,
                false,
                3
            ),
            Err(REFUSED)
        );
    }
}
