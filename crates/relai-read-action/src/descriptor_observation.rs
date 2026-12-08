//! Observation of one already-pinned Linux file, not a path or read grant.
//! The caller separately applies its own byte limits and namespace checks.
use rustix::fs::{OFlags, fcntl_getfl};
use std::{
    fs::{File, Metadata},
    os::unix::fs::MetadataExt,
};

pub(super) struct Observation<'a> {
    file: &'a File,
    before: Metadata,
}
impl<'a> Observation<'a> {
    pub(super) fn begin(file: &'a File) -> Option<Self> {
        let flags = fcntl_getfl(file).ok()?;
        if flags & OFlags::RWMODE != OFlags::RDONLY || flags.contains(OFlags::PATH) {
            return None;
        }
        let before = file.metadata().ok()?;
        (before.is_file() && before.nlink() == 1).then_some(Self { file, before })
    }
    pub(super) fn bytes(&self) -> u64 {
        self.before.len()
    }
    pub(super) fn unchanged(self) -> bool {
        self.file
            .metadata()
            .is_ok_and(|after| stamp(&self.before) == stamp(&after))
    }
}

fn stamp(m: &Metadata) -> (u64, u64, u32, u64, u64, i64, i64, i64, i64) {
    (
        m.dev(),
        m.ino(),
        m.mode(),
        m.nlink(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    )
}
