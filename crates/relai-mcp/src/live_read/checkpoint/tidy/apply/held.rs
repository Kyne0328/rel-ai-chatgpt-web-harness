//! A held descriptor for each original entry. No replacement rename; no
//! removal at a caller-visible path. A failed batch is restored in reverse
//! order before its plan can become claimable again.
use super::{FAIL, UNKNOWN};
use crate::live_read::checkpoint::store::mount_id;
use relai_config_domain::storage::{check_directory_owner, owned_directory_at, owner, stamp};
use ring::rand::{SecureRandom, SystemRandom};
use sha2::{Digest, Sha256};
use std::{
    ffi::{CStr, CString},
    fs::{File, Metadata},
    io::Read,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::MetadataExt,
    },
};

type Result<T> = std::result::Result<T, &'static str>;

fn rename(dir: &File, before: &CStr, after: &CStr) -> Result<()> {
    let fd = dir.as_raw_fd();
    // SAFETY: both are single validated components and dir remains pinned.
    if unsafe {
        libc::renameat2(
            fd,
            before.as_ptr(),
            fd,
            after.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    } != 0
    {
        return Err(FAIL);
    }
    Ok(())
}

fn open(parent: &File, name: &CStr) -> Result<(File, Metadata)> {
    // SAFETY: pin the entry before opening for I/O. A substituted device,
    // directory, FIFO or link is never opened for reading or removed.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_PATH,
        )
    };
    if fd < 0 {
        return Err(FAIL);
    }
    // SAFETY: openat returned a new owned descriptor.
    let file = unsafe { File::from_raw_fd(fd) };
    let meta = file.metadata().map_err(|_| FAIL)?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.uid() != owner()
        || meta.mode() & 0o022 != 0
        || mount_id(&file)? != mount_id(parent)?
    {
        return Err(FAIL);
    }
    Ok((file, meta))
}

pub(super) fn parent(root: &File, label: &str) -> Result<(File, CString)> {
    let mut dir = root.try_clone().map_err(|_| FAIL)?;
    check_directory_owner(&dir).map_err(|_| FAIL)?;
    let mut components = label.split('/').peekable();
    while let Some(part) = components.next() {
        if matches!(part, "" | "." | "..") || part.contains('\\') {
            return Err(FAIL);
        }
        let leaf = CString::new(part).map_err(|_| FAIL)?;
        if components.peek().is_none() {
            return Ok((dir, leaf));
        }
        let child = owned_directory_at(&dir, &leaf).map_err(|_| FAIL)?;
        if mount_id(&child)? != mount_id(&dir)? {
            return Err(FAIL);
        }
        dir = child;
    }
    Err(FAIL)
}

pub(super) struct Entry {
    dir: File,
    leaf: CString,
    quarantine: CString,
    pin: File,
    before: Metadata,
    digest: String,
    staged: bool,
}

impl Entry {
    pub(super) fn new(dir: File, leaf: CString, digest: String) -> Result<Self> {
        let (pin, before) = open(&dir, &leaf)?;
        let mut nonce = [0_u8; 16];
        SystemRandom::new().fill(&mut nonce).map_err(|_| FAIL)?;
        let quarantine = CString::new(format!(".relai-tidy-{:032x}", u128::from_be_bytes(nonce)))
            .map_err(|_| FAIL)?;
        let entry = Self {
            dir,
            leaf,
            quarantine,
            pin,
            before,
            digest,
            staged: false,
        };
        entry.verify()?;
        Ok(entry)
    }

    pub(super) fn verify_parent(&self, root: &File, path: &str) -> Result<()> {
        let (dir, leaf) = parent(root, path)?;
        let a = dir.metadata().map_err(|_| FAIL)?;
        let b = self.dir.metadata().map_err(|_| FAIL)?;
        if leaf != self.leaf || (a.dev(), a.ino()) != (b.dev(), b.ino()) {
            return Err(FAIL);
        }
        Ok(())
    }

    pub(super) fn verify(&self) -> Result<()> {
        let name = if self.staged {
            &self.quarantine
        } else {
            &self.leaf
        };
        let (_, m) = open(&self.dir, name)?;
        let (dev, ino, len, sec, ns, _, _) = stamp(&self.before);
        // renameat2 legitimately changes ctime, but not the other fields.
        if (m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec()) != (dev, ino, len, sec, ns)
            || m.mode() != self.before.mode()
            || (!self.staged && stamp(&m) != stamp(&self.before))
        {
            return Err(FAIL);
        }
        let file =
            File::open(format!("/proc/self/fd/{}", self.pin.as_raw_fd())).map_err(|_| FAIL)?;
        let mut hash = Sha256::new();
        let copied = std::io::copy(&mut file.take(len.checked_add(1).ok_or(FAIL)?), &mut hash)
            .map_err(|_| FAIL)?;
        if copied != len
            || format!("{:x}", hash.finalize()) != self.digest
            || stamp(&self.pin.metadata().map_err(|_| FAIL)?) != stamp(&m)
            || stamp(&open(&self.dir, name)?.1) != stamp(&m)
        {
            return Err(FAIL);
        }
        Ok(())
    }

    fn stage(&mut self) -> Result<()> {
        self.verify()?;
        rename(&self.dir, &self.leaf, &self.quarantine)?;
        self.staged = true;
        self.verify()?;
        self.dir.sync_all().map_err(|_| FAIL)
    }

    fn restore(&mut self) -> Result<()> {
        if self.staged {
            // Never overwrite a file that appeared at the original location.
            // Restore only the very entry we moved, never an injected one.
            let (_, m) = open(&self.dir, &self.quarantine)?;
            if (m.dev(), m.ino()) != (self.before.dev(), self.before.ino()) {
                return Err(UNKNOWN);
            }
            rename(&self.dir, &self.quarantine, &self.leaf)?;
            self.staged = false;
            self.dir.sync_all().map_err(|_| UNKNOWN)?;
        }
        Ok(())
    }

    fn discard(&self) -> Result<()> {
        if !self.staged {
            return Err(UNKNOWN);
        }
        self.verify()?;
        // SAFETY: remove only a fresh private random name in a pinned,
        // owner-controlled directory after rechecking the held file.
        if unsafe { libc::unlinkat(self.dir.as_raw_fd(), self.quarantine.as_ptr(), 0) } != 0
            || self.pin.metadata().map_err(|_| UNKNOWN)?.nlink() != 0
        {
            return Err(UNKNOWN);
        }
        self.dir.sync_all().map_err(|_| UNKNOWN)
    }
}

pub(super) fn apply(
    plan: &mut Entry,
    targets: &mut [Entry],
    mut check: impl FnMut(&[Entry]) -> Result<()>,
) -> Result<()> {
    let result = (|| {
        check(targets)?;
        plan.stage()?;
        for i in 0..targets.len() {
            check(targets)?;
            targets[i].stage()?;
        }
        plan.verify()?;
        for target in targets.iter() {
            target.verify()?;
        }
        check(targets)
    })();
    if let Err(error) = result {
        let mut complete = true;
        for target in targets.iter_mut().rev() {
            if target.restore().is_err() {
                complete = false;
            }
        }
        return if complete && plan.restore().is_ok() {
            Err(error)
        } else {
            Err(UNKNOWN)
        };
    }
    // Once all names have moved and the plan is spent, a failure cannot
    // be reported as an unchanged, retryable operation.
    for target in targets.iter() {
        target.discard().map_err(|_| UNKNOWN)?;
    }
    plan.discard().map_err(|_| UNKNOWN)
}
