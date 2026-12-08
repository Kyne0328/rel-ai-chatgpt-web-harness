//! The host binds display labels to independently admitted file descriptors
//! before handing the call over. Request arguments never supply a descriptor,
//! root, or grant; there is no path open or namespace fallback here.
use crate::{REFUSED, handler, ordinary};
use serde_json::{Map, Value};
use std::{collections::BTreeMap, fs::File};

/// Installed file selection over one to four independently pinned, distinct
/// ordinary files. The authenticated host supplies both handles and individual
/// physical ceilings; labels are never opened here. Take all observations
/// before any byte read and withhold even valid siblings on custody failure.
pub fn call_installed_descriptor_files(
    workspace: &str,
    args: &Map<String, Value>,
    files: &BTreeMap<String, (&File, usize)>,
) -> Result<Value, &'static str> {
    use std::{collections::BTreeSet, os::unix::fs::FileExt};
    if !(1..=4).contains(&files.len())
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
    if files.len() == 1 {
        // The host wire normalizes any single window to a ranges row. Bound
        // physical bytes independently from lossy UTF-8 reply bytes: a
        // complete 16 KiB file can decode to 48 KiB without gaining access
        // to a larger input. The shared planner still validates the window.
        let budget = args
            .get("maxBytes")
            .and_then(Value::as_u64)
            .ok_or(REFUSED)?;
        let single_cap = relai_ordinary_read::MAX_REPLY_BYTES as u64;
        let window = args.contains_key("ranges");
        if args.contains_key("startLine")
            || args.contains_key("endLine")
            || !(1000..=if window { single_cap } else { 3 * single_cap }).contains(&budget)
            || (!window
                && files
                    .values()
                    .any(|(_, cap)| *cap as u64 > budget.min(single_cap)))
        {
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
