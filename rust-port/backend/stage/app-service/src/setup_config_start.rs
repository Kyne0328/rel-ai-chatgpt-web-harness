//! One bounded config observation for the ordinary v7 setup startup path.
//! Setup owns the same existing profile lock across observation, scoped grant
//! admission and the concluding check. No connection state is read here.

use crate::onboarding::{Slot, Store, decode_open_slot};
use std::{
    fs::{self, File, Metadata},
    io,
    os::unix::fs::MetadataExt,
};

const PRIMARY: &str = "config.json";

fn changed() -> io::Error {
    io::Error::other("Private fixture config changed during startup.")
}

#[derive(PartialEq, Eq)]
struct RootStamp {
    dev: u64,
    ino: u64,
    mode: u32,
    uid: u32,
}

impl RootStamp {
    fn at(store: &Store) -> io::Result<Self> {
        let m = fs::symlink_metadata(&store.root).map_err(|_| changed())?;
        // SAFETY: geteuid has no memory preconditions.
        if !m.is_dir() || m.mode() & 0o077 != 0 || m.uid() != unsafe { libc::geteuid() } {
            return Err(changed());
        }
        Ok(Self {
            dev: m.dev(),
            ino: m.ino(),
            mode: m.mode(),
            uid: m.uid(),
        })
    }
}

#[derive(PartialEq, Eq)]
struct FileStamp {
    dev: u64,
    ino: u64,
    size: u64,
    links: u64,
    mode: u32,
    uid: u32,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl From<&Metadata> for FileStamp {
    fn from(m: &Metadata) -> Self {
        Self {
            dev: m.dev(),
            ino: m.ino(),
            size: m.len(),
            links: m.nlink(),
            mode: m.mode(),
            uid: m.uid(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        }
    }
}

/// Exact v7 primary only. The already-open descriptor must still be the
/// currently named object, with unchanged bytes-related metadata, after scoped
/// admission. A noncooperating write/swap fails closed, not into recovery.
pub(crate) struct CurrentPrimary {
    directory: RootStamp,
    file: File,
    stamp: FileStamp,
}

impl CurrentPrimary {
    pub(crate) fn verify(self, store: &Store) -> io::Result<()> {
        let named = fs::symlink_metadata(store.root.join(PRIMARY)).map_err(|_| changed())?;
        let actual = self.file.metadata().map_err(|_| changed())?;
        if RootStamp::at(store)? != self.directory
            || FileStamp::from(&named) != self.stamp
            || FileStamp::from(&actual) != self.stamp
        {
            return Err(changed());
        }
        Ok(())
    }
}

pub(crate) struct StartupPrimary {
    pub(crate) slot: Slot,
    pub(crate) current: Option<CurrentPrimary>,
}

impl StartupPrimary {
    pub(crate) fn read(store: &Store) -> io::Result<Self> {
        let directory = RootStamp::at(store)?;
        let Some((mut file, initial)) = store.open_slot(PRIMARY)? else {
            return Ok(Self {
                slot: Slot::Missing,
                current: None,
            });
        };
        let slot = decode_open_slot(&mut file)?;
        let current = match &slot {
            Slot::Valid(value, bytes) if value["version"].as_u64() == Some(7) => {
                let stamp = FileStamp::from(&initial);
                let after = file.metadata().map_err(|_| changed())?;
                if bytes.len() as u64 != stamp.size || FileStamp::from(&after) != stamp {
                    return Err(changed());
                }
                Some(CurrentPrimary {
                    directory,
                    file,
                    stamp,
                })
            }
            // Missing/invalid/legacy/newer configurations retain the very same
            // established setup/migration/recovery path, including backups.
            _ => None,
        };
        Ok(Self { slot, current })
    }
}

#[cfg(test)]
mod tests {
    use crate::{config, setup_http::Setup};
    use serde_json::json;
    use std::{fs, os::unix::fs::PermissionsExt};

    const SETUP: &str = "owned-synthetic-setup-bearer-fixture";
    const META: &str = "owned-synthetic-metadata-bearer-fixture";

    #[test]
    fn stable_primary_does_not_publish_config_or_touch_backup() {
        let root = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(fs::canonicalize(std::env::temp_dir()).unwrap())
            .unwrap();
        let primary = root.path().join("config.json");
        let backup = root.path().join("config.json.bak");
        let raw = json!({"version":7,"stateDir":root.path(),"workspaces":{},"telemetry":{"diagnosticsEnabled":false}});
        let bytes = serde_json::to_vec(&raw).unwrap();
        fs::write(&primary, &bytes).unwrap();
        fs::set_permissions(&primary, fs::Permissions::from_mode(0o600)).unwrap();
        // A current config does not need to consult even an unusable backup.
        std::os::unix::fs::symlink("outside-backup-slot", &backup).unwrap();
        let setup = Setup::open(root.path(), SETUP.into(), META, None).unwrap();
        let expected = config::normalize(&raw, root.path(), root.path()).unwrap();
        let (normalized, verified) = setup
            .start_config(|candidate| {
                assert_eq!(candidate, &expected);
                Ok("no-grants")
            })
            .unwrap();
        assert_eq!(normalized, expected);
        assert_eq!(verified, "no-grants");
        assert_eq!(fs::read(primary).unwrap(), bytes);
        assert_eq!(
            fs::read_link(backup).unwrap().to_str(),
            Some("outside-backup-slot")
        );
    }

    #[test]
    fn replaced_current_primary_cannot_be_admitted_or_recovered() {
        let root = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(fs::canonicalize(std::env::temp_dir()).unwrap())
            .unwrap();
        let primary = root.path().join("config.json");
        let swapped = root.path().join("temporary-replacement");
        let bytes = b"{\"version\":7,\"workspaces\":{}}";
        // Even equal JSON after a competing atomic replacement is not the
        // admitted descriptor, and must not fall into migration/recovery.
        for slot in [&primary, &swapped] {
            fs::write(slot, bytes).unwrap();
            fs::set_permissions(slot, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let setup = Setup::open(root.path(), SETUP.into(), META, None).unwrap();
        let err = setup
            .start_config(|_| {
                fs::rename(&swapped, &primary).unwrap();
                Ok(())
            })
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "Private fixture config changed during startup."
        );
        assert_eq!(fs::read(primary).unwrap(), bytes);
        assert!(!root.path().join("config.json.bak").exists());
    }
}
