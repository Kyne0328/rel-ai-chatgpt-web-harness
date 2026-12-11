//! Open the stock live WAL only beneath the already selected owner directory.
//! Never initialize, checkpoint, or open a closed/copy journal as authority.
use relai_config_domain::storage::{c_name, open_directory, owner};
use rusqlite::{Connection, OpenFlags, ffi};
use std::{
    ffi::OsStr,
    fs::{File, Metadata},
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::{Path, PathBuf},
    time::Duration,
};

const HISTORY: &str = "TASK_HISTORY_UNAVAILABLE";
const DB_NAME: &str = "durable-state.sqlite";
const SLOTS: [&str; 3] = [
    DB_NAME,
    "durable-state.sqlite-wal",
    "durable-state.sqlite-shm",
];

fn identity(info: &Metadata) -> (u64, u64) {
    (info.dev(), info.ino())
}

fn observe(dir: &File, leaf: &str) -> Result<(u64, u64), &'static str> {
    let node = c_name(OsStr::new(leaf)).map_err(|_| HISTORY)?;
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // Do not reopen+close SQLite's file descriptors for observation. Closing
    // any descriptor on the same file can release the process's POSIX locks.
    // SAFETY: fstatat initializes this stat buffer when its return value is 0;
    // the path is one fixed NUL-terminated leaf under the held directory.
    if unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            node.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(HISTORY);
    }
    let stat = unsafe { stat.assume_init() };
    let parent = dir.metadata().map_err(|_| HISTORY)?;
    if stat.st_dev != parent.dev()
        || parent.mode() & 0o077 != 0
        || stat.st_mode & libc::S_IFMT != libc::S_IFREG
        || stat.st_uid != owner()
        || stat.st_mode & 0o022 != 0
        || stat.st_nlink != 1
    {
        return Err(HISTORY);
    }
    Ok((stat.st_dev, stat.st_ino))
}

pub struct LiveReadHistory {
    db: Connection,
    state: PathBuf,
    files: [(u64, u64); 3],
}

impl LiveReadHistory {
    pub fn open(state: &File, path: &Path) -> Result<Self, &'static str> {
        // Initial sidecars must belong to the state owner. Do not cold-open
        // a closed copy or use immutable mode (it can ignore the live WAL).
        let files = [
            observe(state, SLOTS[0])?,
            observe(state, SLOTS[1])?,
            observe(state, SLOTS[2])?,
        ];
        let current = open_directory(path).map_err(|_| HISTORY)?;
        if identity(&state.metadata().map_err(|_| HISTORY)?)
            != identity(&current.metadata().map_err(|_| HISTORY)?)
        {
            return Err(HISTORY);
        }
        let db = Connection::open_with_flags(
            path.join(DB_NAME),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(|_| HISTORY)?;
        db.busy_timeout(Duration::from_millis(350))
            .map_err(|_| HISTORY)?;
        db.pragma_update(None, "trusted_schema", false)
            .map_err(|_| HISTORY)?;
        db.pragma_update(None, "query_only", true)
            .map_err(|_| HISTORY)?;
        let mode: String = db
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .map_err(|_| HISTORY)?;
        if mode != "wal" {
            return Err(HISTORY);
        }
        let held = Self {
            db,
            state: path.to_owned(),
            files,
        };
        held.verify(state)?;
        Ok(held)
    }

    pub fn connection(&mut self) -> &mut Connection {
        &mut self.db
    }

    pub fn verify(&self, state: &File) -> Result<(), &'static str> {
        let current = open_directory(&self.state).map_err(|_| HISTORY)?;
        if identity(&state.metadata().map_err(|_| HISTORY)?)
            != identity(&current.metadata().map_err(|_| HISTORY)?)
        {
            return Err(HISTORY);
        }
        for (leaf, held) in SLOTS.into_iter().zip(self.files) {
            if observe(&current, leaf)? != held {
                return Err(HISTORY);
            }
        }
        // Check SQLite's actual main database handle, not only a pathname
        // or an independent file descriptor the application opened first.
        let mut moved = -1_i32;
        // SAFETY: the connection stays alive and is not used concurrently;
        // HAS_MOVED writes one C int into its supplied argument.
        let status = unsafe {
            ffi::sqlite3_file_control(
                self.db.handle(),
                c"main".as_ptr(),
                ffi::SQLITE_FCNTL_HAS_MOVED,
                (&mut moved as *mut i32).cast(),
            )
        };
        if status != ffi::SQLITE_OK || moved != 0 {
            return Err(HISTORY);
        }
        Ok(())
    }
}
