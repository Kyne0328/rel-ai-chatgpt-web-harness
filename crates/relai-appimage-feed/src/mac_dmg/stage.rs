//! Stage the fixed pre-seal macOS application inputs. The hosted driver
//! still verifies system linkage, produces the icon and signs the bundle.
use super::{DESKTOP, MCP, Result, identity, measure, open_input};
use std::{
    env,
    ffi::{CString, OsString},
    fs::{File, FileTimes, OpenOptions, Permissions},
    io::{self, Read, Seek},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::Path,
};

// Create only fresh children of already held private directories. No path
// supplied at the command line can select a file name or replace a bundle.
pub(super) fn child(parent: &File, name: &str, directory: bool) -> Result<File> {
    if name.is_empty() || matches!(name, "." | "..") || name.contains('/') {
        return Err("Invalid macOS payload component.".into());
    }
    let part = CString::new(name)?;
    let dir = parent.as_raw_fd();
    let flags = libc::O_NOFOLLOW | libc::O_CLOEXEC;
    // SAFETY: the parent and NUL-terminated, single-component name remain
    // live, and a successful openat returns a new descriptor owned below.
    unsafe {
        let fd = if directory {
            if libc::mkdirat(dir, part.as_ptr(), 0o700) != 0 {
                return Err(io::Error::last_os_error().into());
            }
            libc::openat(dir, part.as_ptr(), flags | libc::O_RDONLY | libc::O_DIRECTORY)
        } else {
            libc::openat(
                dir,
                part.as_ptr(),
                flags | libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
                0o600 as libc::c_int,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(File::from_raw_fd(fd))
    }
}

fn stage_one(
    folder: &File,
    source: &Path,
    output: &Path,
    binary: Option<(u32, &str)>,
) -> Result<()> {
    // Cargo may hardlink an executable into deps; never chmod the source.
    let mut input = open_input(source)?;
    let before = identity(&input)?;
    let metadata = input.metadata()?;
    let mode = metadata.mode() & 0o777;
    if !metadata.is_file()
        || metadata.len() == 0
        || metadata.mode() & 0o7000 != 0
        || (mode & 0o111 != 0) != binary.is_some()
    {
        return Err("Invalid macOS payload source or mode.".into());
    }
    let measured = measure(source, None)?;
    if let Some((cpu, expected)) = binary {
        let mut header = [0; 32];
        input.read_exact(&mut header)?;
        // Native thin little-endian MH_MAGIC_64 and MH_EXECUTE.
        if header[..4] != 0xfeed_facf_u32.to_le_bytes()
            || header[4..8] != cpu.to_le_bytes()
            || header[12..16] != 2_u32.to_le_bytes()
            || measured.digest != expected
        {
            return Err("Wrong macOS executable, architecture or digest.".into());
        }
        input.rewind()?;
    }

    let name = source
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or("Missing macOS payload name.")?;
    let mut staged = child(folder, name, false)?;
    if io::copy(&mut (&mut input).take(measured.size + 1), &mut staged)? != measured.size {
        return Err("macOS payload source changed during copy.".into());
    }
    staged.set_permissions(Permissions::from_mode(mode))?;
    staged.set_times(
        FileTimes::new()
            .set_modified(metadata.modified()?)
            .set_accessed(metadata.accessed()?),
    )?;
    staged.sync_all()?;
    let actual = measure(output, None)?;
    if identity(&input)? != before
        || identity(&open_input(source)?)? != before
        || identity(&open_input(output)?)? != identity(&staged)?
        || staged.metadata()?.nlink() != 1
        || staged.metadata()?.mode() & 0o777 != mode
        || actual.size != measured.size
        || actual.digest != measured.digest
    {
        return Err("macOS payload staging mismatch.".into());
    }
    Ok(())
}

pub(super) fn run(args: &[OsString]) -> Result<()> {
    let [work, built, arch, desktop_sha, mcp_sha] = args else {
        return Err("Expected macOS staging root, Cargo release, arch and two digests.".into());
    };
    let (work, built) = (Path::new(work), Path::new(built));
    let target = built.parent().ok_or("Missing macOS Cargo target.")?;
    let temp = target.parent().ok_or("Missing macOS temporary directory.")?;
    if built.file_name().and_then(|s| s.to_str()) != Some("release")
        || !matches!(
            target.file_name().and_then(|s| s.to_str()),
            Some("relai-native-macos-package-target" | "relai-native-macos-release-target")
        )
        || built.canonicalize()? != built
        || work.canonicalize()? != work
        || work == temp
        || !work.starts_with(temp)
        || work.starts_with(target)
    {
        return Err("Expected a private macOS host staging root and Cargo release.".into());
    }
    let root = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(work)?;
    let meta = root.metadata()?;
    // SAFETY: geteuid has no arguments or preconditions.
    if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err("Expected an owner-private macOS staging root.".into());
    }
    let arch = arch.to_str().ok_or("Invalid macOS payload architecture.")?;
    let cpu = match arch {
        "arm64" => 0x0100_000c,
        "x64" => 0x0100_0007,
        _ => return Err("Invalid macOS payload architecture.".into()),
    };
    let desktop_sha = desktop_sha.to_str().ok_or("Invalid desktop digest.")?;
    let mcp_sha = mcp_sha.to_str().ok_or("Invalid MCP digest.")?;
    let image = child(&root, "image", true)?;
    let bundle = child(&image, "Rel.AI MCP.app", true)?;
    let contents = child(&bundle, "Contents", true)?;
    let app = work.join("image/Rel.AI MCP.app");
    stage_one(
        &child(&contents, "MacOS", true)?,
        &built.join("relai-desktop"),
        &app.join(DESKTOP),
        Some((cpu, desktop_sha)),
    )?;
    stage_one(
        &child(&contents, "Helpers", true)?,
        &built.join("relai-mcp"),
        &app.join(MCP),
        Some((cpu, mcp_sha)),
    )?;
    let resources = child(&contents, "Resources", true)?;
    let repo = env::current_dir()?;
    for name in ["LICENSE", "NOTICE", "THIRD_PARTY_NOTICES.md"] {
        stage_one(
            &resources,
            &repo.join(name),
            &app.join("Contents/Resources").join(name),
            None,
        )?;
    }
    println!(
        "RELAI_MACOS_NATIVE_PAYLOAD_STAGED=rust arch={arch} desktop={desktop_sha} mcp={mcp_sha} notices=3"
    );
    Ok(())
}
