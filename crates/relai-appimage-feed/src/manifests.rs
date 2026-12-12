//! The complete public upload set, not a directory scan. Private Debian and
//! macOS receipts can share the staging directory without becoming assets.
use super::{Result, identity, open_input, write_assembled};
use semver::Version;
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::{
    collections::BTreeMap,
    io::{self, Read},
    path::Path,
};

const SUMS: &str = "SHA256SUMS.txt";
const LIST: &str = "release-assets.txt";

fn require_unpublished(dir: &Path) -> Result<()> {
    match dir.join(LIST).symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
        Ok(_) => Err("withdraw the previous release list before assembly".into()),
    }
}

pub(super) fn generate(dir: &Path, version: &Version) -> Result<()> {
    require_unpublished(dir)?;
    let installer = format!("Rel.AI-MCP-Setup-{version}.exe");
    let stem = format!("Rel.AI-MCP-{version}");
    // Preserve release upload order separately from the checksum sort order.
    let roles = [
        installer.clone(),
        format!("Rel.AI-MCP-Portable-{version}.exe"),
        format!("{installer}.blockmap"),
        "latest.yml".into(),
        format!("{stem}-linux-x64.AppImage"),
        format!("{stem}-linux-x64.deb"),
        "latest-linux.yml".into(),
        format!("{stem}-mac-x64.dmg"),
        format!("{stem}-mac-arm64.dmg"),
        "sbom.cdx.json".into(),
        "latest-mac.yml".into(),
    ];
    let mut hashes = BTreeMap::new();
    let mut inputs = Vec::new();
    for name in &roles {
        let mut file = open_input(&dir.join(name))?;
        let before = identity(&file)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.len() == 0 {
            return Err(format!("expected a nonempty regular release artifact: {name}").into());
        }
        #[cfg(unix)]
        if meta.nlink() != 1 {
            return Err(format!("expected a single-link release artifact: {name}").into());
        }
        let mut digest = Sha256::new();
        if io::copy(&mut file, &mut digest)? != meta.len() || identity(&file)? != before {
            return Err(format!("release artifact changed while hashing: {name}").into());
        }
        hashes.insert(name, digest.finalize());
        inputs.push((file, before));
    }
    let verify_inputs = || -> Result<()> {
        for (name, (file, before)) in roles.iter().zip(&inputs) {
            if identity(file)? != *before || identity(&open_input(&dir.join(name))?)? != *before {
                return Err(format!("release artifact changed during assembly: {name}").into());
            }
        }
        Ok(())
    };
    let sums: String = hashes
        .iter()
        .map(|(name, digest)| format!("{digest:x}  {name}\n"))
        .collect();
    let list = format!("{}\n{SUMS}\n", roles.join("\n"));

    verify_inputs()?;
    write_assembled(dir, SUMS, sums.as_bytes())?;
    // The list is the publication marker. A crash or rejected input must not
    // leave a previous approval paired with a new checksum manifest.
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    let checksums = open_input(&dir.join(SUMS))?;
    let stamp = identity(&checksums)?;
    let mut actual = Vec::new();
    (&checksums)
        .take(sums.len() as u64 + 1)
        .read_to_end(&mut actual)?;
    verify_inputs()?;
    if actual != sums.as_bytes() || identity(&open_input(&dir.join(SUMS))?)? != stamp {
        return Err("release checksums changed before list promotion".into());
    }
    require_unpublished(dir)?;
    write_assembled(dir, LIST, list.as_bytes())?;
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}
