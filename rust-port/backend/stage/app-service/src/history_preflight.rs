//! Metadata-only upgrade preflight. This must not repair, migrate, or publish anything.
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    time::Duration,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const PREVIOUS: &str = "705bc3906ede1d048ec7fbbfe244c8e851155b0bb005acf63a50c394d112d835";
const FINAL: &str = "3dfc51fa964e426ec22c9307acac321953f5a2a10b9d13c725b904edec3da073";
// The supported legacy-native variant is independently replayed in replay-history-legacy-native.mjs.
const FINAL_NATIVE_CATALOG: &str =
    "b1b75cfc42662a1d4a2f9f8a5047239cba51a41d541caca67a37261b8e73c066";
// The release lazily creates the optional search projection, without changing 2/6.
// Only the two complete released catalogs are accepted; no search queries are run here.
const FINAL_SEARCH: &str = "4976baddbeaaf8126b034d256ce7f01b88bbaa3c15ebe8d5d7bd68da68e31fc3";
const FINAL_NATIVE_SEARCH: &str =
    "0983a38af42e13038ca45c0bd359a5eba221bfc243487cad3988f6b973400e34";
const INPUT: &str = "source.sqlite";

fn owner() -> u32 {
    // SAFETY: geteuid has no arguments or memory preconditions.
    unsafe { libc::geteuid() }
}
fn check_root(root: &Path) -> Result<()> {
    let m = fs::symlink_metadata(root)?;
    if !root.is_absolute()
        || root.canonicalize()? != root
        || !m.is_dir()
        || m.uid() != owner()
        || m.mode() & 0o077 != 0
    {
        return Err("Expected a private, canonical offline fixture directory.".into());
    }
    Ok(())
}
fn no_sidecars(root: &Path) -> Result<()> {
    for suffix in ["-wal", "-shm", "-journal"] {
        match fs::symlink_metadata(root.join(format!("{INPUT}{suffix}"))) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Ok(_) => return Err("Expected a closed fixture with no SQLite sidecars.".into()),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

fn open_source(root: &Path) -> Result<fs::Metadata> {
    no_sidecars(root)?;
    let mut source = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(root.join(INPUT))?;
    let m = source.metadata()?;
    if !m.is_file()
        || m.uid() != owner()
        || m.mode() & 0o077 != 0
        || m.nlink() != 1
        || m.len() > 32 * 1024 * 1024
    {
        return Err("Expected a private, bounded, singly linked SQLite snapshot.".into());
    }
    let mut bytes = [0; 20];
    source
        .read_exact(&mut bytes)
        .map_err(|_| "Expected a bounded SQLite file header.")?;
    if &bytes[..16] != b"SQLite format 3\0" || bytes[18..20] != [1, 1] {
        return Err("Expected an offline rollback-journal SQLite snapshot.".into());
    }
    Ok(m)
}

fn same_snapshot(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    a.dev() == b.dev()
        && a.ino() == b.ino()
        && a.len() == b.len()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
        && a.nlink() == b.nlink()
}

fn catalog(db: &Connection) -> Result<&'static str> {
    let mut h = Sha256::new();
    let mut stmt =
        db.prepare("SELECT type,name,tbl_name,coalesce(sql,'') FROM sqlite_schema ORDER BY name")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        for i in 0..4 {
            let bytes = row.get_ref(i)?.as_str()?.as_bytes();
            h.update((bytes.len() as u64).to_be_bytes());
            h.update(bytes);
        }
    }
    Ok(match format!("{:x}", h.finalize()).as_str() {
        PREVIOUS => "extension5_fixture",
        FINAL => "extension6_fixture",
        FINAL_NATIVE_CATALOG => "extension6_retained_native_fixture",
        FINAL_SEARCH => "extension6_search_fixture",
        FINAL_NATIVE_SEARCH => "extension6_retained_native_search_fixture",
        _ => "unrecognized",
    })
}

fn marker(db: &Connection, name: &str) -> rusqlite::Result<Option<String>> {
    db.query_row("SELECT value FROM state_meta WHERE key=?", [name], |r| {
        r.get(0)
    })
    .optional()
}
fn integer(value: &str) -> Option<u64> {
    if value.is_empty()
        || value.len() > 20
        || !value.bytes().all(|c| c.is_ascii_digit())
        || (value.len() > 1 && value.starts_with('0'))
    {
        return None;
    }
    value.parse::<u64>().ok()
}
fn assess(db: &Connection) -> Result<Value> {
    let catalog = catalog(db)?;
    // Do not evaluate state_meta at all through an unknown object or catalog.
    if catalog == "unrecognized" {
        return Ok(result(
            catalog,
            None,
            None,
            "refused",
            "unrecognized_catalog",
        ));
    }
    let base_text = marker(db, "schema_version")?;
    let ext_text = marker(db, "extension_schema_version")?;
    let (base, ext) = (
        base_text.as_deref().and_then(integer),
        ext_text.as_deref().and_then(integer),
    );
    if base.is_none() || (ext.is_none() && ext_text.is_some()) {
        return Ok(result(catalog, base, ext, "refused", "invalid_markers"));
    }
    let base_num = base.expect("validated base");
    if base_num > 5 {
        return Ok(result(catalog, base, ext, "refused", "future_base_schema"));
    }
    if ext.is_some_and(|v| v > 6) {
        return Ok(result(
            catalog,
            base,
            ext,
            "refused",
            "future_extension_schema",
        ));
    }
    if db.query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0))? != "ok" {
        return Ok(result(catalog, base, ext, "refused", "integrity_failed"));
    }
    let (state, code) = match (catalog, base_num, ext) {
        ("extension5_fixture", 2, Some(5)) | ("extension5_fixture", 5, Some(5) | None) => {
            ("not_final", "known_extension_upgrade_pending")
        }
        (
            "extension6_fixture"
            | "extension6_retained_native_fixture"
            | "extension6_search_fixture"
            | "extension6_retained_native_search_fixture",
            2,
            Some(6),
        ) => ("ready", "supported_closed_snapshot"),
        _ => ("refused", "marker_catalog_contradiction"),
    };
    Ok(result(catalog, base, ext, state, code))
}
fn result(
    catalog: &str,
    base: Option<u64>,
    extension: Option<u64>,
    assessment: &str,
    reason: &str,
) -> Value {
    json!({"fixtureOnly":true,"readOnly":true,"catalog":catalog,"schemaVersion":base,
   "extensionSchemaVersion":extension,"assessment":assessment,"reason":reason,"historyReadable":assessment=="ready"})
}

pub fn preflight(root: &Path) -> Result<Value> {
    check_root(root)?;
    let start = open_source(root)?;
    let mut db = Connection::open_with_flags(
        root.join(INPUT),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(Duration::ZERO)?;
    db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")?;
    let read = db.transaction()?; // Read-only transaction; do not obtain a write lock.
    let status = assess(&read)?;
    let end = open_source(root)?;
    if !same_snapshot(&start, &end) {
        return Err("Snapshot changed during preflight.".into());
    }
    Ok(status)
}
