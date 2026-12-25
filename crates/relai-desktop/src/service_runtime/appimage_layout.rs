//! Locate the AppImage payload relative to the running executable, not APPDIR.
//! Only the mounted distribution is supported; extracted directories fail closed.
use std::{
    ffi::OsString,
    fs,
    io::{self, Read},
    os::unix::ffi::OsStringExt,
    path::{Path, PathBuf},
};

const BIN: &str = "usr/bin/rel-ai-mcp";
const RESOURCES: &str = "usr/libexec/rel-ai-mcp-launcher/resources";
// The pinned Type 2 derivative sets both mount labels at build time. A
// legacy updater may preserve a user-chosen name for the outer file; that
// basename must never authorize an arbitrary mount here.
const APPIMAGE_BASENAME: &str = concat!(
    "Rel.AI-MCP-",
    env!("CARGO_PKG_VERSION"),
    "-linux-x64.AppImage"
);
const MAX_MOUNTINFO: usize = 4 * 1024 * 1024;

fn rejected() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "expected the read-only mounted Rel.AI MCP AppImage",
    )
}

fn unescape(field: &[u8]) -> io::Result<PathBuf> {
    let mut decoded = Vec::with_capacity(field.len());
    let mut i = 0;
    while i < field.len() {
        if field[i] == b'\\' {
            let escaped = field.get(i + 1..i + 4).ok_or_else(rejected)?;
            decoded.push(match escaped {
                b"040" => b' ',
                b"011" => b'\t',
                b"012" => b'\n',
                b"134" => b'\\',
                _ => return Err(rejected()),
            });
            i += 4;
        } else {
            decoded.push(field[i]);
            i += 1;
        }
    }
    Ok(PathBuf::from(OsString::from_vec(decoded)))
}

fn mounted_layout(executable: &Path, mountinfo: &[u8]) -> io::Result<(PathBuf, PathBuf)> {
    let root = executable.ancestors().nth(3).ok_or_else(rejected)?;
    if !root.is_absolute()
        || root == Path::new("/")
        || executable.strip_prefix(root).ok() != Some(Path::new(BIN))
    {
        return Err(rejected());
    }
    let mut admitted = false;
    for record in mountinfo
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
    {
        let fields: Vec<_> = record.split(|byte| *byte == b' ').collect();
        let separator = fields
            .iter()
            .position(|field| *field == b"-")
            .ok_or_else(rejected)?;
        if separator < 6 || fields.len() != separator + 4 {
            return Err(rejected());
        }
        let target = unescape(fields[4])?;
        if target == root {
            let kind = fields[separator + 1];
            if admitted
                || fields[3] != b"/"
                || kind.strip_prefix(b"fuse.") != Some(APPIMAGE_BASENAME.as_bytes())
                || fields[separator + 2] != APPIMAGE_BASENAME.as_bytes()
                || !fields[5]
                    .split(|byte| *byte == b',')
                    .any(|option| option == b"ro")
            {
                return Err(rejected());
            }
            admitted = true;
        } else if target.starts_with(root) {
            // No subordinate mount can replace a piece of either payload.
            return Err(rejected());
        }
    }
    if !admitted {
        return Err(rejected());
    }
    Ok((root.to_path_buf(), root.join(RESOURCES)))
}

pub(super) fn resource_root(executable: &Path) -> io::Result<PathBuf> {
    let mut mountinfo = Vec::new();
    fs::File::open("/proc/self/mountinfo")?
        .take((MAX_MOUNTINFO + 1) as u64)
        .read_to_end(&mut mountinfo)?;
    if mountinfo.len() > MAX_MOUNTINFO {
        return Err(rejected());
    }
    let (root, resources) = mounted_layout(executable, &mountinfo)?;
    for path in [executable, resources.as_path()] {
        for component in path.ancestors().take_while(|part| *part != root) {
            let info = fs::symlink_metadata(component)?;
            if info.file_type().is_symlink()
                || (component == executable && !info.is_file())
                || (component != executable && !info.is_dir())
            {
                return Err(rejected());
            }
        }
    }
    Ok(resources)
}

#[cfg(test)]
mod tests {
    use super::*;
    const EXE: &str = "/tmp/mount RelAI/usr/bin/rel-ai-mcp";
    const HOST: &[u8] = b"1 0 8:1 / / rw,relatime - ext4 /dev/test rw\n";
    const IMAGE: &[u8] = concat!(
        "2 1 0:5 / /tmp/mount\\040RelAI ro,nosuid,nodev - fuse.Rel.AI-MCP-",
        env!("CARGO_PKG_VERSION"),
        "-linux-x64.AppImage Rel.AI-MCP-",
        env!("CARGO_PKG_VERSION"),
        "-linux-x64.AppImage ro\n"
    )
    .as_bytes();

    fn proof(rows: &[&[u8]]) -> io::Result<(PathBuf, PathBuf)> {
        mounted_layout(Path::new(EXE), &rows.concat())
    }

    #[test]
    fn host_debian_path_never_qualifies_as_image_payload() {
        assert!(resource_root(Path::new("/usr/bin/rel-ai-mcp")).is_err());
    }

    #[test]
    fn finds_same_image_resources_without_environment() {
        assert_eq!(
            proof(&[HOST, IMAGE]).unwrap().1,
            Path::new("/tmp/mount RelAI").join(RESOURCES)
        );
    }

    #[test]
    fn rejects_extracted_writable_wrong_layout_and_nested_mounts() {
        assert!(proof(&[HOST]).is_err());
        let rw = std::str::from_utf8(IMAGE).unwrap().replacen(
            " ro,nosuid,nodev ",
            " rw,nosuid,nodev ",
            1,
        );
        assert!(proof(&[HOST, rw.as_bytes()]).is_err());
        assert!(proof(&[HOST, IMAGE, IMAGE]).is_err());
        let nested = b"3 2 8:1 / /tmp/mount\\040RelAI/usr/libexec ro - ext4 /dev/test ro\n";
        assert!(proof(&[HOST, IMAGE, nested]).is_err());
        assert!(mounted_layout(Path::new("/usr/bin/rel-ai-mcp"), &[HOST, IMAGE].concat()).is_err());
        let old_generic =
            b"2 1 0:5 / /tmp/mount\\040RelAI ro,nosuid,nodev - fuse.squashfuse squashfuse ro\n";
        assert!(proof(&[HOST, old_generic]).is_err());
        let unpinned = std::str::from_utf8(IMAGE)
            .unwrap()
            .replace(APPIMAGE_BASENAME, "my-desktop.AppImage");
        assert!(proof(&[HOST, unpinned.as_bytes()]).is_err());
        let wrong_version = std::str::from_utf8(IMAGE)
            .unwrap()
            .replace(APPIMAGE_BASENAME, "Rel.AI-MCP-0.0.0-linux-x64.AppImage");
        assert!(proof(&[HOST, wrong_version.as_bytes()]).is_err());
        let wrong_source = concat!(
            "2 1 0:5 / /tmp/mount\\040RelAI ro,nosuid,nodev - fuse.Rel.AI-MCP-",
            env!("CARGO_PKG_VERSION"),
            "-linux-x64.AppImage other ro\n"
        )
        .as_bytes();
        assert!(proof(&[HOST, wrong_source]).is_err());
    }
}
