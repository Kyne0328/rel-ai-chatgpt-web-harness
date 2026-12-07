//! Bind ordinary storage to real, current default config and state. A request
//! never creates, migrates, repairs or opens a backup.
use super::*;
use sha2::{Digest, Sha256};
use std::env;

mod diagnostic_preference;
pub use diagnostic_preference::DiagnosticPreference;

pub struct OwnedDefaultStorage {
    location: ConfigLocation,
    state: File,
    identity: (u64, u64),
}
pub struct StorageObservation {
    pub state_dev: u64,
    pub state_ino: u64,
    pub config_revision: [u8; 32],
    pub workspace_count: usize,
}
fn reject() -> io::Error {
    io::Error::other("Owned storage is not available.")
}

impl OwnedDefaultStorage {
    pub fn admit(location: &ConfigLocation, admitted: &Value) -> io::Result<Self> {
        let home = location.home().to_owned();
        let root = home.join(".rel-ai-mcp");
        // Release reader uses normalized config.stateDir and auditLogPath;
        // release connectionProfile.stateDir uses the effective process
        // override/default separately. Require that all three agree safely.
        if location.config_path() != root.join("config.json")
            || location.absolute_path() != location.config_path()
            || location.has_state_override()
            || env::var_os("XDG_CONFIG_HOME")
                .filter(|v| !v.is_empty())
                .is_some_and(|v| Path::new(&v) != home.join(".config"))
            || env::var_os("REL_AI_ELECTRON_DEV_USER_DATA").is_some_and(|v| !v.is_empty())
        {
            return Err(reject());
        }
        check_layout(&home, admitted)?;
        let state = location.directory(false)?.0;
        let identity = id(&state)?;
        let copy = location.clone();
        let result = Self {
            location: copy,
            state,
            identity,
        };
        result.observe()?;
        Ok(result)
    }

    /// The dashboard-only owner leases the fixed read-only Analytics source.
    /// The independent observer process must capture in its own address
    /// space. This function cannot authorize the dashboard or mint arbitrary
    /// paths. It withholds the returned projection if config/state or main
    /// file identity changes across the operation.
    #[cfg(target_os = "linux")]
    pub fn with_analytics_source<T>(
        &self,
        observe: impl FnOnce(&File, &File) -> io::Result<T>,
    ) -> io::Result<T> {
        use rustix::fs::{Mode, OFlags, openat};
        use std::os::unix::fs::MetadataExt;
        let before = self.observe()?;
        let root = self.state.try_clone()?;
        if root.metadata()?.mode() & 0o777 != 0o700 {
            return Err(reject());
        }
        let open = || -> io::Result<File> {
            Ok(File::from(openat(
                &root,
                "durable-state.sqlite",
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            )?))
        };
        let main = open()?;
        let pin = |file: &File| -> io::Result<(u64, u64)> {
            let m = file.metadata()?;
            if !m.is_file()
                || m.uid() != owner()
                || m.nlink() != 1
                || m.mode() & 0o077 != 0
                || !(512..=8 * 1024 * 1024).contains(&m.len())
                || m.dev() != before.state_dev
            {
                return Err(reject());
            }
            Ok((m.dev(), m.ino()))
        };
        let expected = pin(&main)?;
        let result = observe(&root, &main)?;
        let after = self.observe()?;
        if before.state_dev != after.state_dev
            || before.state_ino != after.state_ino
            || before.config_revision != after.config_revision
            || pin(&open()?)? != expected
            || pin(&main)? != expected
        {
            return Err(reject());
        }
        Ok(result)
    }

    /// Lease the already checked default state root for the read-only
    /// installed extension inventory. Renderer inputs never select a file.
    #[cfg(target_os = "linux")]
    pub fn with_installed_extensions<T>(
        &self, read: impl FnOnce(std::os::fd::OwnedFd)->io::Result<T>,
    )->io::Result<T>{
        let before=self.observe()?;
        let held=self.state.try_clone()?;
        if id(&held)?!=(before.state_dev,before.state_ino) {return Err(reject());}
        let r=read(held.into())?;
        let after=self.observe()?;
        if (before.state_dev,before.state_ino,before.config_revision)
          != (after.state_dev,after.state_ino,after.config_revision){return Err(reject());}
        Ok(r)
    }

    pub fn observe(&self) -> io::Result<StorageObservation> {
        let dir = self.location.directory(false)?;
        if id(&dir.0)? != self.identity || id(&self.state)? != self.identity {
            return Err(reject());
        }
        let name = self.location.name()?;
        let Slot::Valid(snap, value) = dir.read(&name)? else {
            return Err(reject());
        };
        if legacy_version(&value) {
            return Err(reject());
        }
        let normalized = self.location.normalize(&value)?;
        check_layout(self.location.home(), &normalized)?;
        dir.check(&name, &snap)?;
        if id(&self.location.directory(false)?.0)? != self.identity {
            return Err(reject());
        }
        let mut digest = Sha256::new();
        // Private only. Incorporate both bytes and current publication
        // incarnation so an identical replacement also withholds mid-scan.
        digest.update(snap.metadata().ino().to_le_bytes());
        digest.update(snap.metadata().ctime().to_le_bytes());
        digest.update(snap.metadata().ctime_nsec().to_le_bytes());
        digest.update(snap.bytes());
        Ok(StorageObservation {
            state_dev: self.identity.0,
            state_ino: self.identity.1,
            config_revision: digest.finalize().into(),
            workspace_count: normalized["workspaces"]
                .as_object()
                .ok_or_else(reject)?
                .len(),
        })
    }
}
fn id(f: &File) -> io::Result<(u64, u64)> {
    let m = f.metadata()?;
    if !m.is_dir() || m.uid() != owner() || m.nlink() == 0 || m.mode() & 0o022 != 0 {
        return Err(reject());
    }
    Ok((m.dev(), m.ino()))
}
fn check_layout(home: &Path, config: &Value) -> io::Result<()> {
    let state = home.join(".rel-ai-mcp");
    let desktop = home.join(".config/Rel.AI MCP");
    if config["stateDir"].as_str().map(Path::new) != Some(state.as_path())
        || config["auditLogPath"].as_str().map(Path::new)
            != Some(state.join("audit.jsonl").as_path())
    {
        return Err(reject());
    }
    let Some(workspaces) = config["workspaces"].as_object() else {
        return Err(reject());
    };
    for workspace in workspaces.values() {
        let primary = workspace["path"].as_str();
        let sources = workspace["sourcePaths"].as_array().ok_or_else(reject)?;
        for root in std::iter::once(primary).chain(sources.iter().map(Value::as_str)) {
            let root = Path::new(root.ok_or_else(reject)?);
            if !root.is_absolute()
                || [state.as_path(), desktop.as_path()]
                    .into_iter()
                    .any(|r| root.starts_with(r) || r.starts_with(root))
            {
                return Err(reject());
            }
        }
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod analytics_tests {
    use super::*;
    use std::{
        io::Read,
        os::unix::fs::{PermissionsExt, symlink},
    };
    fn setup() -> (
        tempfile::TempDir,
        ConfigLocation,
        OwnedDefaultStorage,
        PathBuf,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("private-fixture");
        fs::create_dir(&home).unwrap();
        let cfg = ConfigLocation::from_parts(home.clone(), home.clone(), None, None).unwrap();
        let admitted = cfg.init().unwrap();
        let source = OwnedDefaultStorage::admit(&cfg, &admitted).unwrap();
        let main = home.join(".rel-ai-mcp/durable-state.sqlite");
        fs::write(&main, vec![0x31; 512]).unwrap();
        fs::set_permissions(&main, fs::Permissions::from_mode(0o600)).unwrap();
        (tmp, cfg, source, main)
    }

    #[test]
    fn analytics_fixed_lease_only() {
        let (_keep, cfg, scope, main) = setup();
        assert_eq!(
            scope
                .with_analytics_source(|root, mut f| {
                    assert!(root.metadata()?.is_dir());
                    let mut first = [0];
                    f.read_exact(&mut first)?;
                    Ok(first[0])
                })
                .unwrap(),
            0x31
        );
        assert_eq!(fs::read(&main).unwrap(), vec![0x31; 512]);
        assert!(
            scope
                .with_analytics_source(|_, _| {
                    let old = main.with_extension("old");
                    fs::rename(&main, &old)?;
                    fs::copy(&old, &main)?;
                    Ok(())
                })
                .is_err()
        );
        let shadow = main.with_extension("shadow");
        fs::rename(&main, &shadow).unwrap();
        symlink(&shadow, &main).unwrap();
        assert!(
            scope
                .with_analytics_source::<()>(|_, _| panic!("symlink must not reach observer"))
                .is_err()
        );
        fs::remove_file(&main).unwrap();
        fs::rename(&shadow, &main).unwrap();
        fs::set_permissions(&main, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(
            scope
                .with_analytics_source::<()>(|_, _| panic!(
                    "bad permissions must not reach observer"
                ))
                .is_err()
        );
        fs::set_permissions(&main, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(
            scope
                .with_analytics_source(|_, _| {
                    let old = cfg.config_path().with_extension("old");
                    fs::rename(cfg.config_path(), &old)?;
                    fs::copy(old, cfg.config_path())?;
                    Ok(())
                })
                .is_err()
        );
    }
}
