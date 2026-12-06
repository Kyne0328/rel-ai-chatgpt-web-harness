//! Exact configuration-byte continuity for a disposable desktop fixture.
//!
//! This is not physical workspace identity or a grant. The native launcher
//! must keep its explicit config path and working directory fixed throughout
//! a session. Equal JSON bytes at a different location do not authorize reuse
//! of a selection, and no project path is inspected by this module.

use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs::{self, File, Metadata},
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::Path,
};

const LIMIT: u64 = 1024 * 1024;
pub const CONFIG_NAME: &str = "fixture.json";
pub const MARKER_NAME: &str = ".relai-native-stdio-fixture";
pub const MARKER_BYTES: &[u8] = b"relai-native-stdio-fixture-v1\n";
const INVALID: &str = "Private fixture configuration could not be verified.";
const CHANGED: &str =
    "Private fixture configuration revision changed. Start a new fixture session.";

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, INVALID)
}

#[derive(Clone, PartialEq, Eq)]
pub struct ConfigRevision(String);

impl ConfigRevision {
    pub fn parse(value: &OsStr) -> io::Result<Self> {
        let value = value.to_str().ok_or_else(invalid)?;
        if value.len() != 64
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(invalid());
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_hex(&self) -> &str {
        &self.0
    }
}

pub struct ConfigSnapshot {
    revision: ConfigRevision,
    bytes: Vec<u8>,
}

impl ConfigSnapshot {
    pub fn revision(&self) -> &ConfigRevision {
        &self.revision
    }

    /// Bytes already read from the admitted descriptor, for native preflight.
    /// A child still has to compare its own fresh snapshot to the revision.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Populates the parser from the already verified bounded bytes, not by
    /// opening the pathname again after checking its hash.
    pub fn verify(self, expected: &ConfigRevision) -> io::Result<Vec<u8>> {
        if &self.revision != expected {
            return Err(io::Error::new(io::ErrorKind::InvalidData, CHANGED));
        }
        Ok(self.bytes)
    }
}

fn file_scope(m: &Metadata, owner_uid: u32) -> bool {
    m.is_file()
        && m.uid() == owner_uid
        && m.mode() & 0o077 == 0
        && m.nlink() == 1
        && (1..=LIMIT).contains(&m.len())
}

fn directory_scope(m: &Metadata, owner_uid: u32) -> bool {
    m.is_dir() && m.uid() == owner_uid && m.mode() & 0o077 == 0
}

fn identity(m: &Metadata) -> (u64, u64) {
    (m.dev(), m.ino())
}

fn file_stamp(m: &Metadata) -> (u64, u64, u64, u64, i64, i64, i64, i64, u32, u32) {
    (
        m.dev(),
        m.ino(),
        m.nlink(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
        m.uid(),
        m.mode(),
    )
}

fn read_stable(mut file: File, before: &Metadata, max: u64) -> io::Result<(Vec<u8>, Metadata)> {
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    let after = file.metadata().map_err(|_| invalid())?;
    if bytes.len() as u64 != before.len() || file_stamp(before) != file_stamp(&after) {
        return Err(invalid());
    }
    Ok((bytes, after))
}

/// Read exactly the fixed config of an explicitly marked owner-private native
/// fixture. The platform caller opens the canonical root no-follow, and both
/// fixed children's descriptors read-only/no-follow/nonblocking relative to
/// that pinned directory. The marker is validated before the config is opened.
pub fn read_snapshot(
    path: &Path,
    owner_uid: u32,
    open_directory: impl FnOnce(&Path) -> io::Result<File>,
    open_child: impl Fn(&File, &OsStr) -> io::Result<File>,
) -> io::Result<ConfigSnapshot> {
    let parent = path
        .parent()
        .filter(|p| path.is_absolute() && p.is_absolute())
        .ok_or_else(invalid)?;
    if path.file_name() != Some(OsStr::new(CONFIG_NAME))
        || fs::canonicalize(parent).map_err(|_| invalid())? != parent
    {
        return Err(invalid());
    }
    let named = fs::symlink_metadata(parent).map_err(|_| invalid())?;
    if !directory_scope(&named, owner_uid) {
        return Err(invalid());
    }
    let directory = open_directory(parent).map_err(|_| invalid())?;
    let directory_meta = directory.metadata().map_err(|_| invalid())?;
    if identity(&directory_meta) != identity(&named) || !directory_scope(&directory_meta, owner_uid)
    {
        return Err(invalid());
    }
    let open = |name: &str| -> io::Result<(File, Metadata)> {
        let file = open_child(&directory, OsStr::new(name)).map_err(|_| invalid())?;
        let m = file.metadata().map_err(|_| invalid())?;
        if !file_scope(&m, owner_uid) {
            return Err(invalid());
        }
        Ok((file, m))
    };

    let (marker, m) = open(MARKER_NAME)?;
    if m.len() != MARKER_BYTES.len() as u64 {
        return Err(invalid());
    }
    let (marker_bytes, marker_meta) = read_stable(marker, &m, MARKER_BYTES.len() as u64)?;
    if marker_bytes != MARKER_BYTES {
        return Err(invalid());
    }
    let (file, before) = open(CONFIG_NAME)?;
    let (bytes, after) = read_stable(file, &before, LIMIT)?;
    let (_, current_marker) = open(MARKER_NAME)?;
    let (_, current_config) = open(CONFIG_NAME)?;
    let end_dir = fs::symlink_metadata(parent).map_err(|_| invalid())?;
    if file_stamp(&marker_meta) != file_stamp(&current_marker)
        || file_stamp(&after) != file_stamp(&current_config)
        || !directory_scope(&end_dir, owner_uid)
        || identity(&directory_meta) != identity(&end_dir)
        || fs::canonicalize(parent).map_err(|_| invalid())? != parent
    {
        return Err(invalid());
    }

    let revision = ConfigRevision(format!("{:x}", Sha256::digest(&bytes)));
    Ok(ConfigSnapshot { revision, bytes })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::DirBuilder,
        os::unix::fs::{DirBuilderExt, PermissionsExt, symlink},
        path::PathBuf,
        sync::atomic::{AtomicUsize, Ordering},
    };

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
                "relai-native-config-revision-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            DirBuilder::new().mode(0o700).create(&root).unwrap();
            Self(root)
        }
        fn path(&self) -> PathBuf {
            self.0.join(CONFIG_NAME)
        }
        fn write(&self, filename: &str, bytes: &[u8]) {
            let path = self.0.join(filename);
            fs::write(&path, bytes).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        fn mark(&self) {
            self.write(MARKER_NAME, MARKER_BYTES);
        }
        fn open_child(&self, name: &OsStr) -> io::Result<File> {
            let path = self.0.join(name);
            if !fs::symlink_metadata(&path)?.is_file() {
                return Err(invalid());
            }
            File::open(path)
        }
        fn read_with(
            &self,
            child: impl Fn(&File, &OsStr) -> io::Result<File>,
        ) -> io::Result<ConfigSnapshot> {
            let uid = fs::metadata(&self.0).unwrap().uid();
            read_snapshot(&self.path(), uid, |path| File::open(path), child)
        }
        fn read(&self) -> io::Result<ConfigSnapshot> {
            self.read_with(|_, name| self.open_child(name))
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn byte_revision_is_exact_and_does_not_claim_project_identity() {
        let fixture = Fixture::new();
        let clone = Fixture::new();
        let captured = br#"{"version":7}"#;
        for root in [&fixture, &clone] {
            root.mark();
            root.write(CONFIG_NAME, captured);
        }
        let first = fixture.read().unwrap();
        let expected = ConfigRevision::parse(first.revision().as_hex().as_ref()).unwrap();
        assert_eq!(first.verify(&expected).unwrap(), captured);
        assert_eq!(fixture.read().unwrap().verify(&expected).unwrap(), captured);
        // Hash-equality alone makes no placement, workspace or grant claim.
        assert_eq!(clone.read().unwrap().verify(&expected).unwrap(), captured);
        fixture.write(CONFIG_NAME, b"{\"version\":7}\n");
        assert_eq!(
            fixture
                .read()
                .unwrap()
                .verify(&expected)
                .unwrap_err()
                .to_string(),
            CHANGED
        );
        assert!(ConfigRevision::parse(OsStr::new(&"A".repeat(64))).is_err());
        assert!(ConfigRevision::parse(OsStr::new("explicitly-not-hex")).is_err());
    }

    #[test]
    fn unmarked_foreign_or_linked_markers_are_refused_before_opening_config() {
        let fixture = Fixture::new();
        let read_marker_only = |_: &File, name: &OsStr| -> io::Result<File> {
            assert_eq!(name, MARKER_NAME, "unapproved config may not be opened");
            fixture.open_child(name)
        };
        fixture.write(CONFIG_NAME, b"{}");
        assert!(fixture.read_with(read_marker_only).is_err());
        fixture.write(MARKER_NAME, b"unrelated fixture marker bytes");
        assert!(fixture.read_with(read_marker_only).is_err());
        let marker = fixture.0.join(MARKER_NAME);
        fs::remove_file(&marker).unwrap();
        fixture.write("marker-spare", MARKER_BYTES);
        symlink("marker-spare", &marker).unwrap();
        assert!(fixture.read_with(read_marker_only).is_err());
        fs::remove_file(&marker).unwrap();
        fs::hard_link(fixture.0.join("marker-spare"), &marker).unwrap();
        assert!(fixture.read_with(read_marker_only).is_err());
    }

    #[test]
    fn non_owned_or_unstable_snapshot_refuses() {
        let fixture = Fixture::new();
        fixture.mark();
        let path = fixture.path();
        let elsewhere = fixture.0.join("spare");
        fixture.write("spare", b"{}");
        symlink(&elsewhere, &path).unwrap();
        assert!(fixture.read().is_err());
        fs::remove_file(&path).unwrap();
        fs::hard_link(&elsewhere, &path).unwrap();
        assert!(fixture.read().is_err());

        fs::remove_file(&path).unwrap();
        fixture.write(CONFIG_NAME, b"{}");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(fixture.read().is_err());

        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_len(LIMIT + 1).unwrap();
        assert!(fixture.read().is_err());

        fixture.write(CONFIG_NAME, b"{}");
        let moved = fixture.0.join("moved");
        let switched = std::cell::Cell::new(false);
        let replaced = fixture.read_with(|_, name| {
            let opened = fixture.open_child(name)?;
            if name == CONFIG_NAME && !switched.replace(true) {
                fs::rename(&path, &moved)?;
                fixture.write(CONFIG_NAME, b"{}");
            }
            Ok(opened)
        });
        assert!(replaced.is_err());

        let checked = fixture.read().unwrap();
        let expected = checked.revision().clone();
        assert_eq!(checked.verify(&expected).unwrap(), b"{}");
        fs::set_permissions(&fixture.0, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(fixture.read().is_err());
    }
}
