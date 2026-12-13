//! Materialize a separate input for electron-builder's portable target.
//! Both endpoints are fixed siblings inside the existing private release stage.
use super::{
    Result, open_input,
    windows_backend::{directory, pin},
};
use std::{
    fs::{self, OpenOptions},
    io::{self, Read},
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

fn materialize(
    root: &Path,
    source: &Path,
    target: &Path,
    parents: &mut Vec<PathBuf>,
) -> Result<()> {
    // Preserve dereference semantics for contained file links and directory
    // junctions. Pin the resolved parent chain, not the logical link, and
    // never follow a second reparse point while reading the resolved path.
    let mut held = Vec::new();
    let mut actual = source.to_owned();
    let mut meta = actual.symlink_metadata()?;
    if linked(&meta) {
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
    }
    if meta.is_file() {
        copy_file(&actual, target)?;
    } else if meta.is_dir() {
        if parents.contains(&actual) {
            return Err("cyclic portable directory link".into());
        }
        let _source = pin(&actual)?;
        fs::create_dir(target)?;
        let _target = pin(target)?;
        parents.push(actual.clone());
        for entry in fs::read_dir(&actual)? {
            let child = entry?;
            materialize(
                root,
                &child.path(),
                &target.join(child.file_name()),
                parents,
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
    materialize(&app, &app, &portable, &mut Vec::new())?;
    no_updater(&app)?;
    no_updater(&portable)
}
