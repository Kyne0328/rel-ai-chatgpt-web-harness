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

/// Installed stdio batch over two to four independently pinned, distinct
/// ordinary files. The authenticated host supplies both handles and individual
/// physical ceilings; labels are never opened here. Take all observations
/// before any byte read and withhold even valid siblings on custody failure.
pub fn call_installed_descriptor_batch(
    workspace: &str,
    args: &Map<String, Value>,
    files: &BTreeMap<String, (&File, usize)>,
) -> Result<Value, &'static str> {
    use std::{collections::BTreeSet, os::unix::fs::FileExt};
    if !(2..=4).contains(&files.len())
        || args.contains_key("maxEntries")
        || !files
            .keys()
            .all(|name| ordinary(name) && handler::ordinary_navigation_label(name))
    {
        return Err(REFUSED);
    }
    // The installed adapter converts selection defaults/overrides to one
    // explicit paths row per admitted file. Reject missing/duplicate/extra
    // descriptor bindings rather than inferring a grant or a directory.
    let rows = args.get("paths").and_then(Value::as_array).ok_or(REFUSED)?;
    if rows.len() != files.len() {
        return Err(REFUSED);
    }
    let mut requested = BTreeSet::new();
    for row in rows {
        let label = row.as_str().ok_or(REFUSED)?;
        if !files.contains_key(label) || !requested.insert(label) {
            return Err(REFUSED);
        }
    }
    with_batch_observation(files, || {
        let granted = files.keys().cloned().collect();
        let mut failed = false;
        let result = handler::call_installed_files(args, workspace, &granted, |label| {
            let &(file, cap) = files.get(label).ok_or(REFUSED)?;
            let data = relai_ordinary_read::read_descriptor_bytes(file, cap)
                .ok()
                .filter(|b| matches!(file.read_at(&mut [0u8; 1], b.len() as u64), Ok(0)));
            data.ok_or_else(|| {
                failed = true;
                REFUSED
            })
        })?;
        if failed { Err(REFUSED) } else { Ok(result) }
    })
}

fn with_batch_observation<T>(
    files: &BTreeMap<String, (&File, usize)>,
    consume: impl FnOnce() -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    use crate::descriptor_observation::Observation;
    use std::{collections::BTreeSet, os::unix::fs::MetadataExt};
    let mut identities = BTreeSet::new();
    let mut observations = Vec::with_capacity(files.len());
    for &(file, cap) in files.values() {
        if cap > relai_ordinary_read::MAX_FILE_BYTES {
            return Err(REFUSED);
        }
        let observation = Observation::begin(file).ok_or(REFUSED)?;
        let meta = file.metadata().map_err(|_| REFUSED)?;
        if observation.bytes() > cap as u64 || !identities.insert((meta.dev(), meta.ino())) {
            return Err(REFUSED);
        }
        observations.push(observation);
    }

    let result = consume()?;
    if !observations.into_iter().all(Observation::unchanged) {
        return Err(REFUSED);
    }
    Ok(result)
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
