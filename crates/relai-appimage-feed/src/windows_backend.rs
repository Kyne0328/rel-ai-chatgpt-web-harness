//! Build the canonical Windows desktop CLI in the private Cargo directory.
//! Publish only after the caller independently measures the result.
use super::{Result, identity, open_input};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom},
    path::{Component, Path, PathBuf},
};

pub(super) const TRIPLE: &str = "x86_64-pc-windows-msvc";
const EXE: &str = "relai-mcp.exe";
const MAX: u64 = 64 * 1024 * 1024;

// Pin the checked directory chain. Windows allows child creation but not
// replacement of an admitted directory until the handles have been dropped.
pub(super) fn pin(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        options
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW);
    }
    let dir = options.open(path)?;
    let meta = dir.metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err("linked Windows backend directory".into());
        }
    }
    if !meta.is_dir() {
        return Err("invalid Windows backend directory".into());
    }
    Ok(dir)
}

pub(super) fn directory(
    base: &Path,
    names: &[&str],
    create: bool,
    held: &mut Vec<File>,
) -> Result<PathBuf> {
    if !base.is_absolute() || base.components().any(|p| p == Component::ParentDir) {
        return Err("expected an absolute Windows backend root".into());
    }
    let parents: Vec<_> = base.ancestors().filter(|p| p.parent().is_some()).collect();
    for dir in parents.into_iter().rev() {
        held.push(pin(dir)?);
    }
    let mut path = base.to_owned();
    for name in names {
        path.push(name);
        if create {
            match path.symlink_metadata() {
                Err(error) if error.kind() == io::ErrorKind::NotFound => fs::create_dir(&path)?,
                Err(error) => return Err(error.into()),
                Ok(_) => {}
            }
        }
        held.push(pin(&path)?);
    }
    Ok(path)
}

fn fingerprint(mut file: &File) -> Result<(u64, String)> {
    let meta = file.metadata()?;
    let len = meta.len();
    if !meta.is_file() || !(64..=MAX).contains(&len) {
        return Err("invalid Windows backend size".into());
    }
    let mut dos = [0; 64];
    file.rewind()?;
    file.read_exact(&mut dos)?;
    let offset = u64::from(u32::from_le_bytes(dos[60..].try_into()?));
    if &dos[..2] != b"MZ" || offset > len - 6 {
        return Err("invalid Windows backend header".into());
    }
    let mut pe = [0; 6];
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(&mut pe)?;
    if &pe != b"PE\0\0\x64\x86" {
        return Err("expected Windows x64 desktop backend".into());
    }
    file.rewind()?;
    let mut hash = Sha256::new();
    if io::copy(&mut file.take(MAX + 1), &mut hash)? != len {
        return Err("Windows desktop backend changed during hashing".into());
    }
    Ok((len, format!("{:x}", hash.finalize())))
}

// As in Windows local setup, rename or discard the open file itself. The
// temporary handle never shares deletion and every ancestor stays pinned.
#[cfg(windows)]
fn publish(file: &File, _tmp: &Path, target: &Path, replace: bool) -> Result<()> {
    use std::{
        mem::offset_of,
        os::windows::{ffi::OsStrExt, io::AsRawHandle},
        ptr,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_RENAME_INFO, FileRenameInfo, SetFileInformationByHandle,
    };
    let mut name: Vec<u16> = target.as_os_str().encode_wide().collect();
    if !target.is_absolute() || name.contains(&0) {
        return Err("invalid Windows backend target".into());
    }
    let count = u32::try_from(name.len() * size_of::<u16>())?;
    name.push(0);
    let offset = offset_of!(FILE_RENAME_INFO, FileName);
    let bytes = offset + name.len() * size_of::<u16>();
    let mut buffer = vec![0_u64; bytes.div_ceil(size_of::<u64>())];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: aligned buffer owns the header and full NUL-terminated UTF-16
    // tail; FileNameLength omits that NUL. The live handle has DELETE access.
    let ok = unsafe {
        (*info).Anonymous.ReplaceIfExists = replace;
        (*info).RootDirectory = ptr::null_mut();
        (*info).FileNameLength = count;
        ptr::copy_nonoverlapping(
            name.as_ptr(),
            buffer.as_mut_ptr().cast::<u8>().add(offset).cast::<u16>(),
            name.len(),
        );
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileRenameInfo,
            info.cast(),
            u32::try_from(bytes)?,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(windows)]
fn discard(file: &File, _tmp: &Path) -> Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
    };
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: the live exclusive handle and the disposition outlive the call.
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&info as *const FILE_DISPOSITION_INFO).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

// Host-side source fixtures exercise the same checks without executing a PE.
#[cfg(unix)]
fn publish(file: &File, tmp: &Path, target: &Path, replace: bool) -> Result<()> {
    if identity(file)? != identity(&open_input(tmp)?)? {
        return Err("Windows backend staging file changed".into());
    }
    if replace {
        fs::rename(tmp, target)?;
    } else {
        fs::hard_link(tmp, target)?;
        discard(file, tmp)?;
    }
    Ok(())
}

#[cfg(unix)]
fn discard(file: &File, tmp: &Path) -> Result<()> {
    if identity(file)? != identity(&open_input(tmp)?)? {
        return Err("refusing to clean an unrelated backend staging file".into());
    }
    fs::remove_file(tmp)?;
    Ok(())
}

// Existing local dist files and the current-unpacked record may be replaced
// by handle, never written through. Missing slots remain create-only.
pub(super) fn output_identity(
    target: &Path,
    local_dist: bool,
) -> Result<Option<super::ArtifactIdentity>> {
    match target.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
        Ok(_) if !local_dist => return Err("occupied Windows staging output".into()),
        Ok(meta) if !meta.is_file() => return Err("invalid Windows dist output".into()),
        Ok(_) => {}
    }
    #[cfg(windows)]
    let file = super::open_windows_file(target, true)?;
    #[cfg(unix)]
    let file = open_input(target)?;
    #[cfg(unix)]
    if std::os::unix::fs::MetadataExt::nlink(&file.metadata()?) != 1 {
        return Err("expected a single-link Windows dist artifact".into());
    }
    Ok(Some(identity(&file)?))
}

// All Windows staging writers publish through their own exclusive handle.
// The desktop backend and local dist handoff may replace checked destinations.
// Private collection and portable staging remain strictly create-only.
pub(super) fn write_staged(
    tmp: &Path,
    target: &Path,
    replace: bool,
    fill: impl FnOnce(&mut File) -> Result<()>,
) -> Result<()> {
    let mut options = OpenOptions::new();
    options.create_new(true).read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            DELETE, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
        };
        options
            .access_mode(FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE)
            .share_mode(0);
    }
    let mut staged = options.open(tmp)?;
    let result = fill(&mut staged).and_then(|()| publish(&staged, tmp, target, replace));
    if let Err(error) = result {
        discard(&staged, tmp)?;
        return Err(error);
    }
    Ok(())
}

// Only the fresh private bootstrap has a build slot. Its compiled-in Cargo
// and sibling crate are fixed; there is no CLI compiler, output or feature
// override. The host already verified both tool versions and stripped its env.
#[cfg(windows)]
pub(super) fn build() -> Result<Value> {
    use std::ffi::OsStr;
    let target = env::current_dir()?;
    let private = target
        .file_name()
        .and_then(OsStr::to_str)
        .and_then(|name| name.strip_prefix("relai-desktop-backend-"))
        .is_some_and(|suffix| {
            suffix.len() == 6 && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
        });
    if !private {
        return Err("expected a private Windows backend build slot".into());
    }
    let mut held = Vec::new();
    let release = directory(&target, &[TRIPLE, "release"], false, &mut held)?;
    let owner = release.join("relai-appimage-feed.exe");
    let _owner = open_input(&owner)?;
    if env::current_exe()?.canonicalize()? != owner.canonicalize()? {
        return Err("unexpected Windows backend bootstrap".into());
    }
    match release.join(EXE).symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
        Ok(_) => return Err("occupied Windows backend build output".into()),
    }
    let cargo = Path::new(env!("CARGO"));
    let rustc = cargo.with_file_name("rustc.exe");
    if !cargo.is_absolute()
        || cargo.file_name() != Some(OsStr::new("cargo.exe"))
        || env::var_os("RUSTC").as_deref() != Some(rustc.as_os_str())
        || env::var("CARGO_NET_OFFLINE").as_deref() != Ok("true")
        || env::var("CARGO_INCREMENTAL").as_deref() != Ok("0")
        || env::var("CARGO_BUILD_JOBS").as_deref() != Ok("2")
    {
        return Err("unexpected Windows backend toolchain or build environment".into());
    }
    let _cargo = open_input(cargo)?;
    let _rustc = open_input(&rustc)?;
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("missing crates root")?;
    let backend = directory(crates, &["relai-mcp"], false, &mut held)?;
    let manifest = backend.join("Cargo.toml");
    let _manifest = open_input(&manifest)?;
    let _lock = open_input(&backend.join("Cargo.lock"))?;
    super::windows_archives::compile_backend(cargo, &manifest, &target)?;
    let built = open_input(&release.join(EXE))?;
    Ok(receipt(&fingerprint(&built)?))
}

fn receipt(expected: &(u64, String)) -> Value {
    json!({
        "assetPath": "bin/relai-native/desktop-backend/relai-mcp.exe",
        "size": expected.0, "sha256": expected.1,
    })
}

pub(super) fn stage(root: &Path, measured: &str) -> Result<Value> {
    let mut held = Vec::new();
    let release = directory(&env::current_dir()?, &[TRIPLE, "release"], false, &mut held)?;
    // Cargo may hardlink this output to deps/. Hold it read-only throughout.
    // By contrast, no existing output slot may have multiple links.
    let mut source = open_input(&release.join(EXE))?;
    let expected = fingerprint(&source)?;
    if measured != expected.1 {
        return Err("Windows backend does not match the measured Cargo output".into());
    }
    let dir = directory(
        root,
        &["bin", "relai-native", "desktop-backend"],
        true,
        &mut held,
    )?;
    for entry in fs::read_dir(&dir)? {
        if entry?.file_name() != EXE {
            return Err("unexpected Windows desktop backend resource".into());
        }
    }
    let target = dir.join(EXE);
    let observe = || -> Result<Option<_>> {
        match target.symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
            Ok(meta) if !meta.is_file() => return Err("invalid Windows backend slot".into()),
            Ok(_) => {}
        }
        let file = open_input(&target)?;
        // Windows identity() already enforces a single link.
        #[cfg(unix)]
        if std::os::unix::fs::MetadataExt::nlink(&file.metadata()?) != 1 {
            return Err("linked Windows backend slot".into());
        }
        let stamp = identity(&file)?;
        let actual = fingerprint(&file)?;
        if stamp != identity(&file)? || stamp != identity(&open_input(&target)?)? {
            return Err("Windows backend slot changed".into());
        }
        Ok(Some((stamp, actual)))
    };
    let previous = observe()?;
    if previous.as_ref().map(|(_, value)| value) != Some(&expected) {
        let tmp = dir.join(format!(".build-{}.tmp", std::process::id()));
        write_staged(&tmp, &target, previous.is_some(), |staged| {
            source.rewind()?;
            if io::copy(&mut source.by_ref().take(MAX + 1), staged)? != expected.0 {
                return Err("Windows backend changed during staging".into());
            }
            staged.sync_all()?;
            let stamp = identity(staged)?;
            if fingerprint(staged)? != expected || stamp != identity(staged)? {
                return Err("Windows backend staging file changed".into());
            }
            // Missing slots never permit replacement. For an existing slot,
            // check the original file immediately before publishing. Win32
            // replaces by name, not by compare-and-swap on a destination ID.
            if observe()? != previous {
                return Err("Windows backend destination changed before publication".into());
            }
            Ok(())
        })?;
        if observe()?.as_ref().map(|(_, value)| value) != Some(&expected) {
            return Err("Windows backend publication mismatch".into());
        }
    }
    Ok(receipt(&expected))
}
