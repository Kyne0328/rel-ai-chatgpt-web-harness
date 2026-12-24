//! Private Windows and Linux dashboard status. No stdin, profile, path argument, or
//! environment variable selects the package. The normal package verifier
//! independently checks this receipt against the measured build inputs.
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

const VERSION: &str = env!("RELAI_MANIFEST_APPLICATION_VERSION");
const LIMIT: usize = 4096;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Provenance {
    schema_version: u32,
    version: String,
    built_at: String,
    source_revision: String,
    source_fingerprint: String,
    dirty: bool,
}

fn status(bytes: &[u8]) -> Option<Value> {
    if bytes.len() > LIMIT {
        return None;
    }
    let doc: Provenance = serde_json::from_slice(bytes).ok()?;
    let revision = doc.source_revision.trim().to_ascii_lowercase();
    let fingerprint = doc.source_fingerprint.trim().to_ascii_lowercase();
    // The package writers and the updater use canonical UTC milliseconds.
    if doc.schema_version != 1
        || doc.version.trim() != VERSION
        || super::millis(doc.built_at.trim()).is_none()
        || !(40..=64).contains(&revision.len())
        || fingerprint.len() != 64
        || !revision
            .bytes()
            .chain(fingerprint.bytes())
            .all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    Some(json!({
        "state": "recorded", "version": VERSION, "buildId": &fingerprint[..12],
        "builtAt": doc.built_at.trim(), "sourceRevision": revision,
        "sourceFingerprint": fingerprint, "sourceDirty": doc.dirty
    }))
}

#[cfg(any(windows, test))]
pub(super) fn resources_root(exe: &Path) -> Option<&Path> {
    if !exe.is_absolute()
        || !exe.ends_with("resources/bin/relai-native/desktop-backend/relai-mcp.exe")
    {
        return None;
    }
    exe.ancestors().nth(4)
}

#[cfg(all(target_os = "linux", feature = "desktop-window-session"))]
pub(crate) fn serve() -> std::io::Result<()> {
    use std::io::{self, Read, Write};
    use std::os::unix::fs::MetadataExt;

    // The shell starts the private backend in its own resources directory.
    // Read only its fixed sibling through the inherited directory, even if
    // the installed package is renamed concurrently. Never select a profile.
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    let resources = std::env::current_dir()?;
    let binary = resources.join("bin/relai-native/desktop-backend/relai-mcp");
    if !resources.ends_with("resources") || std::env::current_exe()? != binary {
        return Err(invalid());
    }
    let path = Path::new("/proc/self/cwd/build-provenance.json");
    let open = || super::existing(path)?.ok_or_else(invalid);
    let file = open()?;
    let before = file.metadata()?;
    if before.len() > LIMIT as u64 {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    (&file).take(LIMIT as u64 + 1).read_to_end(&mut bytes)?;
    let record = status(&bytes).ok_or_else(invalid)?;
    let after = open()?.metadata()?;
    if bytes.len() as u64 != before.len()
        || before.dev() != after.dev()
        || before.ino() != after.ino()
        || before.len() != after.len()
        || before.ctime() != after.ctime()
        || before.ctime_nsec() != after.ctime_nsec()
        || std::env::current_exe()? != binary
        || std::env::current_dir()? != resources
    {
        return Err(invalid());
    }
    writeln!(io::stdout().lock(), "{record}")
}

#[cfg(windows)]
pub(crate) fn serve() -> std::io::Result<()> {
    use std::fs::OpenOptions;
    use std::io::{self, Read, Write};
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::path::{Component, Prefix};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    let exe = std::env::current_exe()?;
    let root = resources_root(&exe).ok_or_else(invalid)?;
    if !matches!(exe.components().next(), Some(Component::Prefix(prefix))
        if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
    {
        return Err(invalid());
    }
    // Hold each installed directory from the drive down, denying junctions
    // and rename/delete while opening the fixed sibling of the bin directory.
    let mut held = Vec::new();
    for path in exe
        .ancestors()
        .skip(1)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .skip(1)
    {
        let directory = OpenOptions::new()
            .read(true)
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        let meta = directory.metadata()?;
        if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(invalid());
        }
        held.push(directory);
    }
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(root.join("build-provenance.json"))?;
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || !super::windows_links::single_file(&file)?
        || meta.len() > LIMIT as u64
    {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    (&file).take(LIMIT as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != meta.len() {
        return Err(invalid());
    }
    let record = status(&bytes).ok_or_else(invalid)?;
    writeln!(io::stdout().lock(), "{record}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_installed_desktop_location_selects_resources() {
        let root = std::env::temp_dir().join("A Detached Package/resources");
        let suffix = "bin/relai-native/desktop-backend/relai-mcp.exe";
        assert_eq!(resources_root(&root.join(suffix)), Some(root.as_path()));
        assert!(resources_root(&root.join("relai-mcp.exe")).is_none());
        assert!(resources_root(&root.join("extra").join(suffix)).is_none());
        assert!(resources_root(&Path::new("resources").join(suffix)).is_none());
    }

    #[test]
    fn exact_status_shape_and_bad_or_unbound_provenance() {
        let doc = json!({
            "schemaVersion": 1, "version": VERSION, "builtAt": "2024-02-29T12:00:00.123Z",
            "sourceRevision": "a".repeat(40), "sourceFingerprint": "BC".repeat(32), "dirty": true
        });
        let parse = |d: &Value| status(&serde_json::to_vec(d).unwrap());
        assert_eq!(
            parse(&doc),
            Some(json!({
                "state": "recorded", "version": VERSION, "builtAt": doc["builtAt"],
                "sourceRevision": doc["sourceRevision"], "sourceFingerprint": "bc".repeat(32),
                "buildId": "bc".repeat(6), "sourceDirty": true
            }))
        );
        for (key, bad) in [
            ("version", json!("other")),
            ("schemaVersion", json!(2)),
            ("builtAt", json!("2023-02-29T12:00:00.123Z")),
            ("sourceRevision", json!("a".repeat(39))),
            ("sourceRevision", json!("a".repeat(65))),
            ("sourceFingerprint", json!("g".repeat(64))),
            ("sourceFingerprint", json!("b".repeat(63))),
            ("dirty", json!("true")),
            ("path", json!("untrusted")),
        ] {
            let mut invalid = doc.clone();
            invalid[key] = bad;
            assert_eq!(parse(&invalid), None, "{key}");
        }
        let mut bytes = serde_json::to_vec(&doc).unwrap();
        bytes.resize(LIMIT + 1, b' ');
        assert!(status(&bytes).is_none());
        assert!(status(&bytes[..LIMIT]).is_some());
    }
}
