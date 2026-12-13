//! Publish only the independently built system-Git probe and its exact v1
//! receipt into the ordinary prepackaged Linux application. No probe runs here.
use super::{
    Result, identity,
    linux_backend::{
        Stamp, directory, held, pin, publish_new_directory, same, unchanged, write_staged,
    },
    open_input,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Permissions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::Path,
};

const SOURCE: &[&str] = &[".system-git-probe", "bin", "relai-native", "linux-x64"];
// The independently verified desktop backend already occupies a sibling.
const PARENT: &[&str] = &["linux-unpacked", "resources", "bin", "relai-native"];
const LEAF: &str = "linux-x64";
const BIN: &str = "relai-git-system-probe";
const MANIFEST: &str = "git-system-probe.json";

fn owned(root: &Path, parts: &[&str]) -> Result<File> {
    let mut dir = directory(root, &[], false)?;
    let check = |dir: &File| -> Result<()> {
        let meta = dir.metadata()?;
        // SAFETY: getuid has no arguments or preconditions.
        if meta.uid() != unsafe { libc::getuid() } || meta.mode() & 0o022 != 0 {
            return Err("invalid Linux probe directory".into());
        }
        Ok(())
    };
    check(&dir)?;
    for part in parts {
        dir = pin(&held(&dir).join(part))?;
        check(&dir)?;
    }
    Ok(dir)
}

struct Asset {
    file: File,
    stamp: Stamp,
    bytes: Vec<u8>,
    name: &'static str,
    mode: u32,
}

impl Asset {
    fn read(dir: &File, name: &'static str, mode: u32, limit: u64) -> Result<Self> {
        let path = held(dir).join(name);
        let file = open_input(&path)?;
        let stamp = identity(&file)?;
        let meta = file.metadata()?;
        // SAFETY: getuid has no arguments or preconditions.
        if !meta.is_file()
            || meta.uid() != unsafe { libc::getuid() }
            || meta.nlink() != 1
            || meta.mode() & 0o7777 != mode
            || meta.len() > limit
        {
            return Err("invalid Linux probe file".into());
        }
        let mut bytes = Vec::new();
        (&file).take(limit + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != meta.len() {
            return Err("Linux probe file changed size".into());
        }
        unchanged(&file, &path, stamp)?;
        Ok(Self {
            file,
            stamp,
            bytes,
            name,
            mode,
        })
    }

    fn write(&self, dir: &File) -> Result<()> {
        write_staged(dir, self.name, false, |out, _, _| {
            out.write_all(&self.bytes)?;
            out.set_permissions(Permissions::from_mode(self.mode))?;
            out.sync_all()?;
            Ok(())
        })?;
        Ok(())
    }
}

fn inventory(dir: &File) -> Result<()> {
    for entry in fs::read_dir(held(dir))? {
        let name = entry?.file_name();
        if name != BIN && name != MANIFEST {
            return Err("unexpected Linux probe file".into());
        }
    }
    Ok(())
}

pub(super) fn stage(root: &Path, measured: &str) -> Result<()> {
    let source = owned(root, SOURCE)?;
    let parent = owned(root, PARENT)?;
    let target = held(&parent).join(LEAF);
    match target.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        _ => return Err("occupied Linux probe directory".into()),
    }
    inventory(&source)?;
    let binary = Asset::read(&source, BIN, 0o755, 8 * 1024 * 1024)?;
    let manifest = Asset::read(&source, MANIFEST, 0o644, 512)?;
    let elf = &binary.bytes;
    if elf.len() < 64
        || &elf[..7] != b"\x7fELF\x02\x01\x01"
        || !matches!(u16::from_le_bytes([elf[16], elf[17]]), 2 | 3)
        || elf[18..20] != [62, 0]
    {
        return Err("expected Linux x64 probe".into());
    }
    if format!("{:x}", Sha256::digest(elf)) != measured {
        return Err("Linux probe digest mismatch".into());
    }
    let receipt = json!({
        "schemaVersion": 1, "platform": "linux", "arch": "x64", "binary": BIN,
        "sha256": measured, "size": elf.len(),
    });
    if manifest.bytes.as_slice() != format!("{receipt}\n").as_bytes() {
        return Err("Linux probe manifest mismatch".into());
    }

    // Keep partial output out of the public leaf. On failure the caller
    // preserves the private stage for diagnostics, never for promotion.
    let temp = format!(".probe-{}.tmp", std::process::id());
    let path = held(&parent).join(&temp);
    fs::DirBuilder::new().mode(0o755).create(&path)?;
    let staged = pin(&path)?;
    let pair = [binary, manifest];
    for asset in &pair {
        asset.write(&staged)?;
    }
    let verify = |path: &Path| -> Result<()> {
        if !same(&source, &owned(root, SOURCE)?)?
            || !same(&parent, &owned(root, PARENT)?)?
            || !same(&staged, &pin(path)?)?
        {
            return Err("Linux probe directory changed".into());
        }
        inventory(&source)?;
        inventory(&staged)?;
        for asset in &pair {
            unchanged(&asset.file, &held(&source).join(asset.name), asset.stamp)?;
            if Asset::read(&staged, asset.name, asset.mode, asset.bytes.len() as u64)?.bytes
                != asset.bytes
            {
                return Err("Linux probe copy mismatch".into());
            }
        }
        Ok(())
    };
    verify(&path)?;
    publish_new_directory(&parent, &temp, LEAF)?;
    verify(&target)
}
