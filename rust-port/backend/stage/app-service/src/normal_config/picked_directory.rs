//! Linux descriptor-only check for an already validated native choice.
//! This identifies the selected directory at the time of metadata commit;
//! future filesystem consumers still need to constrain their own opens.
use super::dashboard_workspace::validate_source;
use std::{
    ffi::CString,
    fs::{File, OpenOptions},
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
};

#[derive(Debug)]
pub(super) struct SelectionChanged;
impl std::fmt::Display for SelectionChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Choose the project folder again before saving.")
    }
}
impl std::error::Error for SelectionChanged {}

/// Retaining every descriptor prevents inode reuse during the short approval
/// lifetime and catches both leaf replacement and movement to a new ancestor.
pub struct PickedDirectory {
    path: String,
    chain: Vec<File>,
}
impl PickedDirectory {
    const MAX_COMPONENTS: usize = 64;
    pub fn capture(path: &str) -> io::Result<Self> {
        validate_source(path).map_err(io::Error::other)?;
        let pin = Self {
            path: path.to_owned(),
            chain: Self::open_chain(path)?,
        };
        pin.require_current()?;
        Ok(pin)
    }

    pub(super) fn selected_path(&self) -> &str {
        &self.path
    }

    fn open_chain(path: &str) -> io::Result<Vec<File>> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "Invalid selected folder");
        let tail = path.strip_prefix('/').ok_or_else(invalid)?;
        let flags = libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // O_PATH is a directory descriptor only, not permission to read it.
        let root = OpenOptions::new()
            .read(true)
            .custom_flags(flags)
            .open("/")?;
        let mut chain = vec![root];
        for component in tail.split('/') {
            if chain.len() > Self::MAX_COMPONENTS || matches!(component, "" | "." | "..") {
                return Err(invalid());
            }
            let name = CString::new(component).map_err(|_| invalid())?;
            let parent = chain.last().expect("always holds root");
            // SAFETY: both inputs remain live across this single metadata
            // open. Each lookup is one component; symlinks are refused.
            let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: successful openat provides a new unique descriptor.
            chain.push(unsafe { File::from_raw_fd(fd) });
        }
        Ok(chain)
    }

    pub(super) fn require_current(&self) -> io::Result<()> {
        let changed = || io::Error::new(io::ErrorKind::PermissionDenied, SelectionChanged);
        let current = Self::open_chain(&self.path).map_err(|_| changed())?;
        if self.chain.len() != current.len() {
            return Err(changed());
        }
        for (a, b) in self.chain.iter().zip(current.iter()) {
            let a = a.metadata().map_err(|_| changed())?;
            let b = b.metadata().map_err(|_| changed())?;
            if a.dev() != b.dev() || a.ino() != b.ino() || !a.is_dir() || !b.is_dir() {
                return Err(changed());
            }
        }
        Ok(())
    }
}
