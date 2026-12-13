//! Stage the desktop-enabled Linux CLI built in the private Cargo target.
//! The installed default and the headless stdio CLI are not selected here.
use super::{Result, identity, open_input};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env,
    ffi::CString,
    fs::{self, File, OpenOptions, Permissions},
    io::{self, Read, Seek},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Component, Path, PathBuf},
};

const EXE: &str = "relai-mcp";
const RELEASE: &[&str] = &["x86_64-unknown-linux-gnu", "release"];
const OUTPUT: &[&str] = &["bin", "relai-native", "desktop-backend"];
const MAX: u64 = 64 * 1024 * 1024;
pub(super) type Stamp = (u64, u64, u64, i64, i64);

// Resolve one component at a time relative to an open directory. A renamed
// parent cannot redirect subsequent operations to a different directory.
pub(super) fn held(dir: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()))
}

pub(super) fn pin(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_PATH)
        .open(path)
}

pub(super) fn directory(root: &Path, suffix: &[&str], create: bool) -> Result<File> {
    if !root.is_absolute() {
        return Err("expected an absolute Linux backend root".into());
    }
    let mut dir = pin(Path::new("/"))?;
    for part in root.components() {
        match part {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(name) => dir = pin(&held(&dir).join(name))?,
            _ => return Err("invalid Linux backend root".into()),
        }
    }
    for name in suffix {
        let path = held(&dir).join(name);
        if create {
            match fs::create_dir(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        dir = pin(&path)?;
    }
    Ok(dir)
}

pub(super) fn same(left: &File, right: &File) -> io::Result<bool> {
    let (a, b) = (left.metadata()?, right.metadata()?);
    Ok((a.dev(), a.ino()) == (b.dev(), b.ino()))
}

fn inventory(dir: &File, temporary: Option<&str>) -> Result<()> {
    for entry in fs::read_dir(held(dir))? {
        let name = entry?.file_name();
        if name != EXE && !temporary.is_some_and(|tmp| name == tmp) {
            return Err("unexpected Linux desktop backend resource".into());
        }
    }
    Ok(())
}

pub(super) fn unchanged(file: &File, path: &Path, stamp: Stamp) -> Result<()> {
    if identity(file)? != stamp || identity(&open_input(path)?)? != stamp {
        return Err("Linux desktop backend changed".into());
    }
    Ok(())
}

fn measure(mut file: &File, path: &Path, cargo: bool) -> Result<(Stamp, String)> {
    let stamp = identity(file)?;
    let meta = file.metadata()?;
    if !meta.is_file() || !(64..=MAX).contains(&meta.len()) {
        return Err("invalid Linux backend size".into());
    }
    // Cargo may hardlink its output to deps/. Never write through that link
    // or allow a second link to a staged or previously published executable.
    if !cargo && meta.nlink() != 1 {
        return Err("linked Linux backend slot".into());
    }
    if meta.mode() & 0o111 == 0 {
        return Err("missing Linux backend execute permission".into());
    }
    let mut header = [0; 20];
    file.rewind()?;
    file.read_exact(&mut header)?;
    if &header[..6] != b"\x7fELF\x02\x01" || header[18..20] != [62, 0] {
        return Err("expected Linux x64 desktop backend".into());
    }
    file.rewind()?;
    let mut hash = Sha256::new();
    if io::copy(&mut file.take(MAX + 1), &mut hash)? != meta.len() {
        return Err("Linux backend changed during hashing".into());
    }
    unchanged(file, path, stamp)?;
    Ok((stamp, format!("{:x}", hash.finalize())))
}

fn publish(dir: &File, name: &str, target: &str, replace: bool) -> Result<()> {
    let fd = dir.as_raw_fd();
    let from = CString::new(name)?;
    let to = CString::new(target)?;
    let flags = if replace { 0 } else { libc::RENAME_NOREPLACE };
    // SAFETY: both names are single NUL-terminated components and the same
    // directory descriptor remains open for the entire atomic rename.
    if unsafe { libc::renameat2(fd, from.as_ptr(), fd, to.as_ptr(), flags) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

pub(super) fn publish_new_directory(dir: &File, from: &str, to: &str) -> Result<()> {
    if [from, to]
        .into_iter()
        .any(|name| Path::new(name).file_name() != Some(std::ffi::OsStr::new(name)))
    {
        return Err("invalid Linux staging directory name".into());
    }
    publish(dir, from, to, false)
}

// The backend and the Linux archive collector use the same descriptor-bound
// publication. Only the already-checked backend may replace an existing file.
pub(super) fn write_staged(
    dir: &File,
    target: &str,
    replace: bool,
    write: impl FnOnce(&mut File, &Path, &str) -> Result<()>,
) -> Result<File> {
    if Path::new(target).file_name() != Some(std::ffi::OsStr::new(target))
        || (replace && target != EXE)
    {
        return Err("invalid Linux staging name".into());
    }
    let name = format!(".build-{}.tmp", std::process::id());
    let tmp = held(dir).join(&name);
    let mut staged = OpenOptions::new()
        .create_new(true)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)?;
    let result =
        write(&mut staged, &tmp, &name).and_then(|()| publish(dir, &name, target, replace));
    if let Err(error) = result {
        if same(&staged, &open_input(&tmp)?)? && staged.metadata()?.nlink() == 1 {
            fs::remove_file(tmp)?;
        }
        return Err(error);
    }
    Ok(staged)
}

pub(super) fn stage(root: &Path, measured: &str) -> Result<Value> {
    let work = env::current_dir()?;
    let release = directory(&work, RELEASE, false)?;
    let input = held(&release).join(EXE);
    let source = open_input(&input)?;
    let (source_id, digest) = measure(&source, &input, true)?;
    if measured != digest {
        return Err("Linux backend does not match the measured Cargo output".into());
    }
    let size = source.metadata()?.len();
    let dir = directory(root, OUTPUT, true)?;
    let verify = || -> Result<()> {
        if !same(&release, &directory(&work, RELEASE, false)?)?
            || !same(&dir, &directory(root, OUTPUT, false)?)?
        {
            return Err("Linux desktop backend directory changed".into());
        }
        unchanged(&source, &input, source_id)
    };
    inventory(&dir, None)?;
    let target = held(&dir).join(EXE);
    let previous = match target.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
        Ok(meta) if !meta.is_file() => return Err("invalid Linux backend slot".into()),
        Ok(_) => {
            let file = open_input(&target)?;
            let (stamp, hash) = measure(&file, &target, false)?;
            Some((file, stamp, hash))
        }
    };
    let published = match previous {
        Some((file, _, hash)) if hash == digest => file,
        old => write_staged(&dir, EXE, old.is_some(), |staged, tmp, name| {
            let mut reader = &source;
            reader.rewind()?;
            if io::copy(&mut reader.take(MAX + 1), staged)? != size {
                return Err("Linux backend changed during staging".into());
            }
            staged.set_permissions(Permissions::from_mode(0o755))?;
            staged.sync_all()?;
            let (stamp, hash) = measure(staged, tmp, false)?;
            if hash != digest {
                return Err("Linux backend staging digest mismatch".into());
            }
            verify()?;
            inventory(&dir, Some(name))?;
            unchanged(staged, tmp, stamp)?;
            // A missing slot never permits replacement. For an occupied
            // one recheck the original just before rename, not an inode CAS.
            if let Some((file, stamp, _)) = &old {
                unchanged(file, &target, *stamp)?;
            }
            Ok(())
        })?,
    };
    if !same(&published, &open_input(&target)?)?
        || measure(&published, &target, false)?.1 != digest
    {
        return Err("Linux backend publication mismatch".into());
    }
    inventory(&dir, None)?;
    verify()?;
    Ok(json!({
        "assetPath": "bin/relai-native/desktop-backend/relai-mcp",
        "size": size, "sha256": digest,
    }))
}
