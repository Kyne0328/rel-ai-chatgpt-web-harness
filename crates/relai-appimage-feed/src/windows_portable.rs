//! Materialize the portable builder input and the current Windows application.
//! The private clone dereferences links; the local copy preserves symlinks.
use super::{
    Result, open_input,
    windows_backend::{directory, output_identity, pin, write_staged},
};
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

fn no_updater(app: &Path) -> Result<()> {
    match app.join("resources/app-update.yml").symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => Err("unexpected portable updater configuration".into()),
    }
}

fn copy_file(source: &Path, target: &Path) -> Result<()> {
    // Source files may be hardlinked by the builder. Never share an inode
    // with the portable input: NSIS preparation must not modify either copy.
    let input = open_input(source)?;
    let before = input.metadata()?;
    if !before.is_file() {
        return Err("expected a regular portable input".into());
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    let mut output = options.open(target)?;
    let expected = before.len();
    let copied = io::copy(&mut (&input).take(expected.saturating_add(1)), &mut output)?;
    let after = input.metadata()?;
    if copied != expected
        || output.metadata()?.len() != expected
        || after.len() != expected
        || after.modified()? != before.modified()?
    {
        return Err("portable input changed during copy".into());
    }
    output.set_permissions(before.permissions())?;
    Ok(())
}

fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(unix)]
    {
        meta.is_symlink()
    }
}

// Node 26's cpSyncCopyDir with verbatimSymlinks=false creates an absolute
// link for a symlink, but MSVC treats directory junctions as directories.
// Keep those two cases distinct. The portable archive still dereferences both.
#[cfg(windows)]
fn preserve_link(source: &Path, held: &mut Vec<fs::File>) -> Result<bool> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::{
        Storage::FileSystem::{
            FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FileAttributeTagInfo,
            GetFileInformationByHandleEx,
        },
        System::SystemServices::{IO_REPARSE_TAG_MOUNT_POINT, IO_REPARSE_TAG_SYMLINK},
    };
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(source)?;
    let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
    // SAFETY: the open reparse handle and the complete writable tag record
    // outlive this synchronous query. Deny writes/deletion through the copy.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileAttributeTagInfo,
            (&mut tag as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error().into());
    }
    held.push(file);
    match tag.ReparseTag {
        IO_REPARSE_TAG_SYMLINK => Ok(true),
        IO_REPARSE_TAG_MOUNT_POINT => Ok(false),
        _ => Err("unsupported Windows unpacked reparse point".into()),
    }
}

fn copy_link(actual: &Path, target: &Path, is_dir: bool) -> Result<()> {
    let _referent = if is_dir {
        pin(actual)?
    } else {
        open_input(actual)?
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::{symlink_dir, symlink_file};
        use std::path::{Component, Prefix};
        // Node strips the verbatim path prefix on a local Windows drive.
        let mut parts = actual.components();
        let Some(Component::Prefix(prefix)) = parts.next() else {
            return Err("missing unpacked link drive".into());
        };
        let (Prefix::VerbatimDisk(drive) | Prefix::Disk(drive)) = prefix.kind() else {
            return Err("expected a local Windows unpacked link".into());
        };
        let mut link = PathBuf::from(format!("{}:\\", char::from(drive)));
        link.extend(parts.skip(1));
        if is_dir {
            symlink_dir(&link, target)?;
        } else {
            symlink_file(&link, target)?;
        }
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(actual, target)?;
    if !target.symlink_metadata()?.is_symlink() || target.canonicalize()? != actual {
        return Err("unpacked symbolic link changed during copy".into());
    }
    Ok(())
}

fn materialize(
    root: &Path,
    source: &Path,
    target: &Path,
    parents: &mut Vec<PathBuf>,
    current: bool,
) -> Result<()> {
    // As in the first portable pass, only existing targets contained within
    // the admitted application may be resolved.
    let mut held = Vec::new();
    let mut actual = source.to_owned();
    let mut meta = actual.symlink_metadata()?;
    if linked(&meta) {
        #[cfg(windows)]
        let keep = current && preserve_link(source, &mut held)?;
        #[cfg(unix)]
        let keep = current;
        actual = source.canonicalize()?;
        if !actual.starts_with(root) {
            return Err("portable link escapes the unpacked application".into());
        }
        directory(
            actual.parent().ok_or("invalid portable link")?,
            &[],
            false,
            &mut held,
        )?;
        meta = actual.symlink_metadata()?;
        if linked(&meta) {
            return Err("portable link target changed".into());
        }
        if keep {
            copy_link(&actual, target, meta.is_dir())?;
            if source.canonicalize()? != actual {
                return Err("unpacked link changed during copy".into());
            }
            return Ok(());
        }
    }
    if meta.is_file() {
        copy_file(&actual, target)?;
    } else if meta.is_dir() {
        if parents.contains(&actual) {
            return Err("cyclic portable directory link".into());
        }
        let _source = pin(&actual)?;
        if !current || !parents.is_empty() {
            fs::create_dir(target)?;
        }
        let _target = pin(target)?;
        parents.push(actual.clone());
        for entry in fs::read_dir(&actual)? {
            let child = entry?;
            materialize(
                root,
                &child.path(),
                &target.join(child.file_name()),
                parents,
                current,
            )?;
        }
        parents.pop();
    } else {
        return Err("unexpected portable input type".into());
    }
    if !held.is_empty() && source.canonicalize()? != actual {
        return Err("portable link changed during copy".into());
    }
    Ok(())
}

pub(super) fn stage(staging: &Path) -> Result<()> {
    // No user-selected destination, reuse of an occupied slot, or cleanup
    // by pathname. The existing caller retains failed stages for diagnostics.
    let mut held = Vec::new();
    let app = directory(staging, &["win-unpacked"], false, &mut held)?.canonicalize()?;
    let targets = directory(staging, &[".artifact-targets"], false, &mut held)?;
    let portable = targets.join("portable-win-unpacked");
    let _resources = pin(&app.join("resources"))?;
    no_updater(&app)?;
    materialize(&app, &app, &portable, &mut Vec::new(), false)?;
    no_updater(&app)?;
    no_updater(&portable)
}

fn fallback_slot(name: &str) -> bool {
    let Some((time, pid)) = name.strip_prefix("win32-").and_then(|s| s.rsplit_once('-')) else {
        return false;
    };
    let pattern = b"0000-00-00T00-00-00-000Z";
    time.len() == pattern.len()
        && time.bytes().zip(pattern).all(|(b, &p)| {
            if p == b'0' {
                b.is_ascii_digit()
            } else {
                b == p
            }
        })
        && pid
            .parse::<u32>()
            .is_ok_and(|n| n != 0 && n.to_string() == pid)
}

// The controller guard has already cleared the preferred slot or selected
// a unique fallback. Never remove, merge into, or follow an occupied slot.
pub(super) fn current(staging: &Path, slot: &str) -> Result<()> {
    let preferred = slot == "win-unpacked";
    if !preferred && !fallback_slot(slot) {
        return Err("invalid Windows unpacked slot".into());
    }
    let mut held = Vec::new();
    let app = directory(staging, &["win-unpacked"], false, &mut held)?.canonicalize()?;
    let _resources = pin(&app.join("resources"))?;
    let exe = open_input(&app.join("Rel.AI MCP.exe"))?;
    let updater = open_input(&app.join("resources/app-update.yml"))?;
    if exe.metadata()?.len() == 0 || updater.metadata()?.len() == 0 {
        return Err("incomplete Windows unpacked application".into());
    }
    let dist = directory(&std::env::current_dir()?, &["dist"], false, &mut held)?;
    if dist.canonicalize()?.starts_with(&app) {
        return Err("cannot copy unpacked application inside itself".into());
    }
    let marker = dist.join("current-unpacked.json");
    let previous = output_identity(&marker, true)?;
    let (target, relative) = if preferred {
        (dist.join(slot), slot.to_owned())
    } else {
        let parent = directory(&dist, &["unpacked-builds"], true, &mut held)?;
        if parent.canonicalize()?.starts_with(&app) {
            return Err("cannot nest a Windows unpacked fallback".into());
        }
        (parent.join(slot), format!("unpacked-builds/{slot}"))
    };
    fs::create_dir(&target)?;
    let _output = pin(&target)?;
    materialize(&app, &app, &target, &mut Vec::new(), true)?;
    let _copied_resources = pin(&target.join("resources"))?;
    let copied_exe = open_input(&target.join("Rel.AI MCP.exe"))?;
    let copied_updater = open_input(&target.join("resources/app-update.yml"))?;
    if copied_exe.metadata()?.len() != exe.metadata()?.len()
        || copied_updater.metadata()?.len() != updater.metadata()?.len()
    {
        return Err("incomplete Windows unpacked copy".into());
    }
    let document = serde_json::json!({
        "schemaVersion": 2, "generatedAt": super::provenance::timestamp(),
        "platform": "win32", "relativePath": relative, "preferredPathAvailable": preferred,
    });
    let tmp = dist.join(format!(".current-{}.tmp", std::process::id()));
    write_staged(&tmp, &marker, previous.is_some(), |file| {
        serde_json::to_writer_pretty(&mut *file, &document)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        if output_identity(&marker, true)? != previous {
            return Err("Windows unpacked record changed during copy".into());
        }
        Ok(())
    })
}
