//! Record the measured source once, before the Windows or Linux package
//! splits into its archive targets. The checkout measurement remains the caller's.
use super::{Result, identity, open_input};
use semver::Version;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
};
use time::OffsetDateTime;

fn hex(value: &Value, min: usize) -> Result<&str> {
    let text = value.as_str().ok_or("missing source digest")?;
    if !(min..=64).contains(&text.len())
        || !text
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err("invalid source digest".into());
    }
    Ok(text)
}

pub(super) fn timestamp() -> String {
    let now = OffsetDateTime::now_utc();
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        now.year(),
        now.month() as u8,
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
        now.millisecond()
    )
}

pub(super) enum Platform {
    Windows,
    Linux,
}

pub(super) fn write(resources: &Path, version: &Version, platform: Platform) -> Result<()> {
    let platform = match platform {
        Platform::Windows => "Windows",
        Platform::Linux => "Linux",
    };
    let mut input = Vec::new();
    io::stdin().lock().take(4097).read_to_end(&mut input)?;
    if input.len() > 4096 || !resources.symlink_metadata()?.is_dir() {
        return Err(format!("invalid {platform} provenance input").into());
    }
    let source: Value = serde_json::from_slice(&input)?;
    if source.as_object().is_none_or(|obj| obj.len() != 4)
        || source["version"] != version.to_string()
    {
        return Err("build provenance does not match the packaged version".into());
    }
    let revision = hex(&source["sourceRevision"], 40)?;
    let fingerprint = hex(&source["sourceFingerprint"], 64)?;
    let dirty = source["dirty"].as_bool().ok_or("missing checkout state")?;

    let path = resources.join("package.json");
    let manifest = open_input(&path)?;
    let before = identity(&manifest)?;
    let metadata = manifest.metadata()?;
    if !metadata.is_file() || metadata.len() > 1024 * 1024 {
        return Err(format!("invalid packaged {platform} manifest").into());
    }
    let package: Value = serde_json::from_reader((&manifest).take(1024 * 1024 + 1))?;
    if package["name"] != "rel-ai-mcp"
        || package["version"] != source["version"]
        || before != identity(&manifest)?
        || before != identity(&open_input(&path)?)?
    {
        return Err(format!("{platform} build package identity changed").into());
    }
    let built_at = timestamp();
    let document = json!({
        "schemaVersion": 1, "version": version.to_string(), "builtAt": built_at,
        "sourceRevision": revision, "sourceFingerprint": fingerprint, "dirty": dirty,
    });
    let mut bytes = serde_json::to_vec_pretty(&document)?;
    bytes.push(b'\n');
    // An occupied slot (including an old JS writer) must stop packaging.
    let mut out = File::create_new(resources.join("build-provenance.json"))?;
    out.write_all(&bytes)?;
    out.sync_all()?;
    Ok(())
}
