//! Private owner inputs shared by installed Snapshot observations. The profile
//! supplies names, never a request or decoded action frame. Ordinary repository
//! entries and the two existing private state readers have different scopes.
use super::{direct, profile_path};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone)]
pub struct SnapshotPaths {
    state: PathBuf,
    private: BTreeSet<PathBuf>,
    inputs: BTreeSet<PathBuf>,
    identities: BTreeSet<(u64, u64)>,
}

impl SnapshotPaths {
    pub fn from_profile(
        state: &File,
        private: &[PathBuf],
        config: &Path,
        audit: Option<&Path>,
    ) -> Result<Self, &'static str> {
        let state = profile_path(state)?;
        let inputs = direct::protected_paths(
            config,
            &audit.map(Path::to_owned).into_iter().collect::<Vec<_>>(),
        )?;
        let mut private = direct::protected_paths(&state, private)?;
        private.extend(inputs.iter().cloned());
        let identities = inputs
            .iter()
            .filter_map(|path| fs::metadata(path).ok())
            .filter(|metadata| metadata.is_file())
            .map(|m| (m.dev(), m.ino()))
            .collect();
        Ok(Self {
            state,
            private,
            inputs,
            identities,
        })
    }

    /// A forbidden leaf must not even become a skipped listing/Git row.
    pub fn visible(&self, path: &Path) -> bool {
        self.outside(path, &self.private)
    }

    pub fn ordinary(&self, path: &Path) -> bool {
        !direct::blocked(path, &self.private)
            && self.visible(path)
            && fs::canonicalize(path).map_or_else(
                |error| error.kind() == std::io::ErrorKind::NotFound,
                |physical| !direct::blocked(&physical, &self.private),
            )
    }

    /// The journal and verified extension catalog are authorized state sinks,
    /// not workspace data. A config or audit collision is still private.
    pub fn state_entry(&self, path: &Path) -> bool {
        (path.starts_with(self.state.join("operation-journal"))
            || path.starts_with(self.state.join("extensions")))
            && self.outside(path, &self.inputs)
            && fs::canonicalize(path).is_ok_and(|physical| physical == path)
    }

    pub fn git_exclusions(&self, root: &Path) -> Option<Vec<String>> {
        // A status pathspec cannot protect Git's own metadata inputs.
        let mut paths = Vec::new();
        for entry in &self.private {
            if let Ok(relative) = entry.strip_prefix(root) {
                let name = relative.to_str()?;
                if name.is_empty()
                    || relative.starts_with(".git")
                    || relative
                        .file_name()
                        .is_some_and(|leaf| leaf == ".gitignore" || leaf == ".gitattributes")
                {
                    return None;
                }
                paths.push(format!(":(exclude,literal){name}"));
            }
        }
        Some(paths)
    }

    /// No link (including a replaced parent), device, or shared hardlink
    /// can enter a prefix/tail read. The caller rechecks its own label.
    pub fn open(&self, path: &Path) -> Option<File> {
        if !self.ordinary(path) && !self.state_entry(path) {
            return None;
        }
        let file = crate::linux::snapshot_file(path).ok()?;
        let metadata = file.metadata().ok()?;
        (!self.identities.contains(&(metadata.dev(), metadata.ino()))).then_some(file)
    }

    /// A resumable skill scan borrows no pathname-selected directory handle.
    /// Reopen only the already pinned local directory for bounded getdents.
    pub fn skill_directory(
        &self,
        path: &Path,
        extension: bool,
    ) -> std::io::Result<rustix::fs::Dir> {
        use rustix::fs::{Dir, Mode, OFlags, openat};
        if !(if extension {
            path == self.state.join("extensions") && self.state_entry(path)
        } else {
            self.ordinary(path)
        }) {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        let held = crate::linux::pin(path)?;
        let fd = openat(
            &held,
            ".",
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::DIRECTORY,
            Mode::empty(),
        )?;
        Ok(Dir::new(fd)?)
    }

    /// Enumerate the held descriptor; a path replacement cannot redirect
    /// read_dir to a different directory during the observation.
    pub fn entries(&self, path: &Path) -> std::io::Result<Vec<PathBuf>> {
        use std::os::fd::AsRawFd;
        if !self.ordinary(path) {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        let directory = crate::linux::pin(path)?;
        let before = directory.metadata()?;
        let mut entries = fs::read_dir(format!("/proc/self/fd/{}", directory.as_raw_fd()))?
            .filter_map(Result::ok)
            .map(|entry| path.join(entry.file_name()))
            .collect::<Vec<_>>();
        let after = crate::linux::pin(path)?.metadata()?;
        if before.dev() != after.dev() || before.ino() != after.ino() {
            return Err(std::io::Error::other("Directory changed during Snapshot."));
        }
        entries.sort();
        Ok(entries)
    }

    fn outside(&self, path: &Path, denied: &BTreeSet<PathBuf>) -> bool {
        if !path.is_absolute()
            || path
                .components()
                .any(|p| p == std::path::Component::ParentDir)
            || denied.iter().any(|base| path.starts_with(base))
        {
            return false;
        }
        let physical = match fs::canonicalize(path) {
            Ok(physical) => physical,
            Err(e) => return e.kind() == std::io::ErrorKind::NotFound,
        };
        !denied.iter().any(|base| physical.starts_with(base))
            && fs::metadata(&physical).is_ok_and(|m| !self.identities.contains(&(m.dev(), m.ino())))
    }
}
