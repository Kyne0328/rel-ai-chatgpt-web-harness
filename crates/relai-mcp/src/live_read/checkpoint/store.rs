//! Publish reviews and tidy plans under the held profile. Nothing ever replaces
//! an existing entry. A lost acknowledgement never unlinks the published file.
use super::{Record, UNAVAILABLE};
use relai_config_domain::storage::{check_directory_owner, existing, owned_directory_at, owner};
use relai_read_action::with_review_checkpoint;
use std::{
    ffi::{CStr, CString},
    fs::File,
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::MetadataExt,
    },
};

type Failure = &'static str;

pub(super) fn private(dir: &File) -> Result<(u64, u64), Failure> {
    check_directory_owner(dir).map_err(|_| UNAVAILABLE)?;
    let m = dir.metadata().map_err(|_| UNAVAILABLE)?;
    if !m.is_dir() || m.mode() & 0o077 != 0 {
        return Err(UNAVAILABLE);
    }
    Ok((m.dev(), m.ino()))
}

// Compare pinned mount identities too: a same-device bind is not a child.
pub(super) fn mount_id(file: &File) -> Result<u64, Failure> {
    let info = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", file.as_raw_fd()))
        .map_err(|_| UNAVAILABLE)?;
    info.lines()
        .find_map(|line| line.strip_prefix("mnt_id:"))
        .and_then(|id| id.trim().parse().ok())
        .ok_or(UNAVAILABLE)
}

pub(super) fn child(parent: &File, name: &CStr, create: bool) -> Result<File, Failure> {
    private(parent)?;
    if create {
        // SAFETY: fixed ASCII or an owner-derived, component-safe key.
        let made = unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) };
        if made != 0 && io::Error::last_os_error().kind() != io::ErrorKind::AlreadyExists {
            return Err(UNAVAILABLE);
        }
        parent.sync_all().map_err(|_| UNAVAILABLE)?;
    }
    let held = owned_directory_at(parent, name).map_err(|_| UNAVAILABLE)?;
    private(&held)?;
    if mount_id(parent)? != mount_id(&held)? {
        return Err(UNAVAILABLE);
    }
    Ok(held)
}

pub(super) fn publish(
    profile: &File,
    record: &Record,
    published: &mut bool,
    check: impl FnMut() -> Result<(), Failure>,
) -> Result<(), Failure> {
    publish_under(
        profile,
        c"review-checkpoints",
        record,
        published,
        check,
        None,
    )
}

pub(super) fn publish_tidy(
    profile: &File,
    record: &Record,
    published: &mut bool,
    check: impl FnMut() -> Result<(), Failure>,
    mut journal: impl FnMut() -> Result<(), Failure>,
) -> Result<(), Failure> {
    if matches!(record.key.as_str(), "" | "." | "..")
        || !record
            .key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        || !record.id.starts_with("tidy_")
        || !record
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(UNAVAILABLE);
    }
    publish_under(
        profile,
        c"workspace-tidy",
        record,
        published,
        check,
        Some(&mut journal),
    )
}

fn publish_under(
    profile: &File,
    bucket: &CStr,
    record: &Record,
    published: &mut bool,
    mut check: impl FnMut() -> Result<(), Failure>,
    journal: Option<&mut dyn FnMut() -> Result<(), Failure>>,
) -> Result<(), Failure> {
    let key = CString::new(record.key.as_bytes()).map_err(|_| UNAVAILABLE)?;
    let leaf = CString::new(format!("{}.json", record.id)).map_err(|_| UNAVAILABLE)?;
    let shelf = child(profile, bucket, true)?;
    let dir = child(&shelf, &key, true)?;
    let verify = || {
        let current = child(profile, bucket, false)?;
        if private(&current)? != private(&shelf)?
            || private(&child(&current, &key, false)?)? != private(&dir)?
        {
            return Err(UNAVAILABLE);
        }
        Ok(())
    };

    // Stage anonymously in the pinned directory. No attacker-controlled staging
    // pathname, no unlinked cleanup race and no overwrite fallback.
    // SAFETY: the parent descriptor is held and "." is a static C literal.
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            c".".as_ptr(),
            libc::O_TMPFILE | libc::O_RDWR | libc::O_CLOEXEC,
            0o600 as libc::c_uint,
        )
    };
    if fd < 0 {
        return Err(UNAVAILABLE);
    }
    // SAFETY: openat returned a fresh descriptor owned by this call.
    let mut staged = unsafe { File::from_raw_fd(fd) };
    staged
        .write_all(record.bytes.as_bytes())
        .map_err(|_| UNAVAILABLE)?;
    staged.sync_all().map_err(|_| UNAVAILABLE)?;
    let before = staged.metadata().map_err(|_| UNAVAILABLE)?;
    if !before.is_file()
        || before.uid() != owner()
        || before.nlink() != 0
        || before.mode() & 0o7777 != 0o600
        || before.len() != record.bytes.len() as u64
    {
        return Err(UNAVAILABLE);
    }
    let source = CString::new(format!("/proc/self/fd/{fd}")).map_err(|_| UNAVAILABLE)?;
    check()?;
    verify()?;
    // SAFETY: follow only our own live anonymous descriptor, never the target.
    // linkat is atomic and fails if any target entry, including a link, exists.
    let linked = unsafe {
        libc::linkat(
            libc::AT_FDCWD,
            source.as_ptr(),
            dir.as_raw_fd(),
            leaf.as_ptr(),
            libc::AT_SYMLINK_FOLLOW,
        )
    };
    if linked != 0 {
        return Err(UNAVAILABLE);
    }
    *published = true;
    dir.sync_all().map_err(|_| UNAVAILABLE)?;
    verify()?;
    if let Some(append) = journal {
        // The one writer call is allowed only after the exact plan is
        // visible and durable. Losing its ack must never replay either write.
        let read_back = || {
            verify()?;
            let (file, named) = existing(&dir, &leaf)
                .map_err(|_| UNAVAILABLE)?
                .ok_or(UNAVAILABLE)?;
            if (named.dev(), named.ino()) != (before.dev(), before.ino())
                || named.mode() & 0o7777 != 0o600
                || named.len() != before.len()
            {
                return Err(UNAVAILABLE);
            }
            let mut bytes = Vec::with_capacity(record.bytes.len());
            file.take(before.len() + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| UNAVAILABLE)?;
            if bytes != record.bytes.as_bytes() {
                return Err(UNAVAILABLE);
            }
            Ok(())
        };
        read_back()?;
        check()?;
        append()?;
        read_back()?;
        return check();
    }
    let (_, named) = existing(&dir, &leaf)
        .map_err(|_| UNAVAILABLE)?
        .ok_or(UNAVAILABLE)?;
    if (named.dev(), named.ino()) != (before.dev(), before.ino())
        || named.mode() & 0o7777 != 0o600
        || !with_review_checkpoint(profile, &record.key, &record.id, |b| {
            b == record.bytes.as_bytes()
        })
        .map_err(|_| UNAVAILABLE)?
    {
        return Err(UNAVAILABLE);
    }
    check()
}
