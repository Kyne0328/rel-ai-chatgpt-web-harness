//! One configured Git executable and its physical identity. Only the fixed
//! Edit/Commit command guests use this owner; it never accepts guest argv.
use super::{DENIED, Grant};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    os::{fd::AsRawFd, unix::{fs::{MetadataExt, OpenOptionsExt}, process::CommandExt}},
    path::PathBuf,
    process::Command,
};

pub(super) fn stamp(m: &Metadata) -> String {
    let ns = |seconds, fractional| i128::from(seconds) * 1_000_000_000 + i128::from(fractional);
    format!(
        "{}/{}/{}/{}/{}/{}",
        m.dev(),
        m.ino(),
        m.mode(),
        m.size(),
        ns(m.mtime(), m.mtime_nsec()),
        ns(m.ctime(), m.ctime_nsec())
    )
}

pub(super) struct PinnedGit {
    executable: PathBuf,
    file: File,
    stamp: String,
    stale: &'static str,
}

impl PinnedGit {
    pub(super) fn new(host: &mut Grant, expected: &[String; 2], stale: &'static str) -> Result<Self, &'static str> {
        let git = host.git.as_mut().ok_or(DENIED)?;
        let executable = PathBuf::from(&git.executable);
        if !executable.is_absolute() || !git.hooks_path.is_absolute() {
            return Err(DENIED);
        }
        let file = OpenOptions::new().read(true).custom_flags(libc::O_PATH)
            .open(&executable).map_err(|_| DENIED)?;
        let meta = file.metadata().map_err(|_| DENIED)?;
        if !meta.is_file() || meta.mode() & 0o111 == 0
            || expected != &[meta.dev().to_string(), meta.ino().to_string()]
        {
            return Err(DENIED);
        }
        git.executable = format!("/proc/{}/fd/{}", std::process::id(), file.as_raw_fd());
        Ok(Self { executable, file, stamp: stamp(&meta), stale })
    }

    pub(super) fn bind(&self, command: &mut Command) -> Result<(), &'static str> {
        if stamp(&self.file.metadata().map_err(|_| DENIED)?) != self.stamp
            || stamp(&fs::metadata(&self.executable).map_err(|_| DENIED)?) != self.stamp
        {
            return Err(self.stale);
        }
        command.arg0(&self.executable);
        Ok(())
    }
}

pub(super) fn unsafe_git_environment_key(key: &str) -> bool {
    // Explicitly allowed global/system config remains a protected config
    // source, as in stock. Never let structural selectors replace the
    // authenticated worktree or inject command-level config.
    matches!(
        key,
        "GIT_DIR"
            | "GIT_WORK_TREE"
            | "GIT_COMMON_DIR"
            | "GIT_INDEX_FILE"
            | "GIT_OBJECT_DIRECTORY"
            | "GIT_ALTERNATE_OBJECT_DIRECTORIES"
            | "GIT_NAMESPACE"
            | "GIT_CEILING_DIRECTORIES"
            | "GIT_DISCOVERY_ACROSS_FILESYSTEM"
            | "GIT_CONFIG"
            | "GIT_CONFIG_COUNT"
            | "GIT_CONFIG_PARAMETERS"
    ) || key.starts_with("GIT_CONFIG_KEY_")
        || key.starts_with("GIT_CONFIG_VALUE_")
        || key.starts_with("LD_")
        || key.starts_with("DYLD_")
}
