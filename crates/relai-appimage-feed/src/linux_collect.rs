//! Assemble the fixed Linux updater payload in the private release stage.
//! The installed client's resolver independently checks this exact copy
//! before the caller may discard builder output or touch dist.
use super::{
    Result, identity,
    linux_backend::{directory, held, same, unchanged, write_staged},
    open_input,
};
use semver::Version;
use sha2::{Digest, Sha256};
use std::{
    fs::{File, Permissions},
    io::{self, Read, Seek},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
};

const SOURCE: &[&str] = &[".artifact-targets", "linux-output"];

fn digest(mut file: &File, size: u64) -> Result<[u8; 32]> {
    file.rewind()?;
    let mut hash = Sha256::new();
    if io::copy(&mut file.take(size.saturating_add(1)), &mut hash)? != size {
        return Err("Linux release artifact changed size".into());
    }
    Ok(hash.finalize().into())
}

pub(super) fn collect(root: &Path, version: &Version, include_deb: bool) -> Result<()> {
    let stage = directory(root, &[], false)?;
    let output = directory(root, SOURCE, false)?;
    let verify = || -> Result<()> {
        if !same(&stage, &directory(root, &[], false)?)?
            || !same(&output, &directory(root, SOURCE, false)?)?
        {
            return Err("Linux release directory changed".into());
        }
        Ok(())
    };
    let stem = format!("Rel.AI-MCP-{version}-linux-x64");
    let mut names = vec![format!("{stem}.AppImage")];
    // Only the combined stock package has an Electron DEB. Do not admit
    // another directory, caller-supplied basename or independent native DEB.
    if include_deb {
        names.push(format!("{stem}.deb"));
    }
    names.push("latest-linux.yml".to_owned());

    // Preflight the complete set before writing, including the final metadata
    // slot. Builder diagnostics and other unrelated entries never get copied.
    let mut inputs = Vec::new();
    for name in names {
        let source = held(&output).join(&name);
        match held(&stage).join(&name).symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            _ => return Err("occupied Linux staging output".into()),
        }
        let file = open_input(&source)?;
        let stamp = identity(&file)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.len() == 0 || meta.nlink() != 1 || meta.mode() & 0o7000 != 0 {
            return Err("expected a nonempty single-link Linux release artifact".into());
        }
        if name.ends_with(".AppImage") && meta.mode() & 0o111 == 0 {
            return Err("expected an executable Linux AppImage".into());
        }
        inputs.push((name, source, file, stamp, meta.len(), meta.mode() & 0o777));
    }
    let mut collected = Vec::new();
    for (name, source, file, stamp, size, mode) in &inputs {
        let staged = write_staged(&stage, name, false, |out, tmp, _| {
            if io::copy(&mut file.take(size.saturating_add(1)), out)? != *size {
                return Err("Linux release artifact changed during collection".into());
            }
            out.set_permissions(Permissions::from_mode(*mode))?;
            out.sync_all()?;
            let staged_id = identity(out)?;
            if digest(file, *size)? != digest(out, *size)? || out.metadata()?.nlink() != 1 {
                return Err("Linux release copy mismatch".into());
            }
            verify()?;
            unchanged(file, source, *stamp)?;
            unchanged(out, tmp, staged_id)
        })?;
        collected.push((identity(&staged)?, staged));
    }
    for ((name, source, file, stamp, _, mode), (staged_id, staged)) in inputs.iter().zip(&collected)
    {
        unchanged(file, source, *stamp)?;
        unchanged(staged, &held(&stage).join(name), *staged_id)?;
        let meta = staged.metadata()?;
        if meta.nlink() != 1 || meta.mode() & 0o7777 != *mode {
            return Err("Linux release copy changed".into());
        }
    }
    verify()
}
