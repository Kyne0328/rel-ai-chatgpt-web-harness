//! Windows client configuration and NSIS feed inputs. The external .blockmap
//! adjacent to the installer is a gzip member, not an AppImage trailer.
use super::{
    File, MAX_JSON, MAX_MAP, Path, Read, Result, Seek, SeekFrom, identity, open_input, verify_map,
};
use flate2::bufread::GzDecoder;
use semver::Version;
use serde_json::Value;
use std::io::Write;

/// Copy only the packaged application's GitHub publish settings, never the
/// target-specific publish override that disables the external feed writer.
pub(super) fn stage_config(app: &Path, version: &Version, manifest: &Path) -> Result<()> {
    let input = open_input(manifest)?;
    let before = identity(&input)?;
    if !input.metadata()?.is_file() || input.metadata()?.len() > 1024 * 1024 {
        return Err("expected the Electron package manifest".into());
    }
    let package: Value = serde_json::from_reader((&input).take(1024 * 1024 + 1))?;
    if before != identity(&input)?
        || before != identity(&open_input(manifest)?)?
        || package["version"] != version.to_string()
    {
        return Err("Windows package identity changed".into());
    }
    let name = package["name"]
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or("package name is required for the Windows updater cache")?;
    let publish = &package["build"]["publish"];
    let provider = publish
        .get(0)
        .unwrap_or(publish)
        .as_object()
        .filter(|config| config.get("provider").and_then(Value::as_str) == Some("github"))
        .ok_or("Windows automatic updates require a GitHub publish configuration")?;
    let mut yaml = String::new();
    let keys = ["provider", "owner", "repo", "releaseType"];
    for key in keys.into_iter().chain(
        provider
            .keys()
            .map(String::as_str)
            .filter(|key| !keys.contains(key) && *key != "updaterCacheDirName"),
    ) {
        let Some(value) = provider.get(key).filter(|value| !value.is_null()) else {
            continue;
        };
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err("unsupported GitHub publish field".into());
        }
        yaml.push_str(&format!("{key}: {}\n", scalar(value)?));
    }
    let cache = Value::String(format!("{}-updater", name.to_lowercase()));
    yaml.push_str(&format!("updaterCacheDirName: {}\n", scalar(&cache)?));
    let mut output = File::create_new(app.join("resources").join("app-update.yml"))?;
    output.write_all(yaml.as_bytes())?;
    output.sync_all()?;
    Ok(())
}

fn scalar(value: &Value) -> Result<String> {
    match value {
        Value::String(text)
            if !text.is_empty()
                && text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b)) =>
        {
            Ok(text.clone())
        }
        Value::String(_) | Value::Number(_) | Value::Bool(_) => Ok(serde_json::to_string(value)?),
        _ => Err("expected a scalar GitHub publish option".into()),
    }
}

pub(super) fn check(dir: &Path, name: &str, file: &mut File, size: u64) -> Result<()> {
    // The NSIS bootstrapper can itself be a 32-bit PE with an x64 payload.
    let mut dos = [0_u8; 64];
    file.read_exact(&mut dos)?;
    let offset = u32::from_le_bytes(dos[60..].try_into()?);
    if &dos[..2] != b"MZ" || offset < 64 {
        return Err("expected a Windows setup executable".into());
    }
    file.seek(SeekFrom::Start(u64::from(offset)))?;
    let mut pe = [0; 6];
    file.read_exact(&mut pe)?;
    if &pe[..4] != b"PE\0\0" || !matches!(&pe[4..], [0x4c, 0x01] | [0x64, 0x86]) {
        return Err("unexpected Windows installer PE header".into());
    }

    let path = dir.join(format!("{name}.blockmap"));
    let map = open_input(&path)?;
    let before = identity(&map)?;
    let length = map.metadata()?.len();
    if !(1..=u64::from(MAX_MAP)).contains(&length) {
        return Err("invalid Windows installer block map length".into());
    }
    let mut compressed = Vec::with_capacity(length as usize);
    (&map).take(length + 1).read_to_end(&mut compressed)?;
    if compressed.len() as u64 != length
        || before != identity(&map)?
        || before != identity(&open_input(&path)?)?
    {
        return Err("Windows installer block map changed while reading".into());
    }
    let mut decoder = GzDecoder::new(compressed.as_slice());
    let mut json = Vec::new();
    decoder.by_ref().take(MAX_JSON + 1).read_to_end(&mut json)?;
    if json.len() as u64 > MAX_JSON || !decoder.into_inner().is_empty() {
        return Err("invalid Windows installer gzip block map".into());
    }
    verify_map(&json, size)
}
