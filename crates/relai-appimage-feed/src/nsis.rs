//! Embedded GitHub client configuration and NSIS feed inputs. The external .blockmap
//! adjacent to the installer is a gzip member, not an AppImage trailer.
use super::windows_backend;
use super::{
    File, MAX_JSON, MAX_MAP, Path, Read, Result, Seek, SeekFrom, identity, open_input, verify_map,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use blake2::{Blake2b, digest::consts::U18};
use flate2::bufread::GzDecoder;
use semver::Version;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{self, Write};

// Assemble only the four named Windows release roles in the private stage.
// No scan of builder outputs, dist access or publication decisions here.
pub(super) fn collect(staging: &Path, version: &Version) -> Result<()> {
    let mut held = Vec::new();
    let output = windows_backend::directory(staging, &[".artifact-targets"], false, &mut held)?;
    let nsis = windows_backend::directory(&output, &["nsis-output"], false, &mut held)?;
    let portable = windows_backend::directory(&output, &["portable-output"], false, &mut held)?;
    copy_set(&nsis, &portable, staging, version, false)
}

// The normal package command sets cwd to the checked-out project and verifies
// the collected feed before this call. No alternate destination is accepted.
pub(super) fn dist(staging: &Path, version: &Version) -> Result<()> {
    let mut held = Vec::new();
    let stage = windows_backend::directory(staging, &[], false, &mut held)?;
    let dist = windows_backend::directory(&std::env::current_dir()?, &["dist"], false, &mut held)?;
    copy_set(&stage, &stage, &dist, version, true)
}

fn copy_set(
    nsis: &Path,
    portable: &Path,
    output: &Path,
    version: &Version,
    local_dist: bool,
) -> Result<()> {
    let setup = format!("Rel.AI-MCP-Setup-{version}.exe");
    let observe = |target: &Path| windows_backend::output_identity(target, local_dist);
    let mut inputs = Vec::new();
    // Pin every input, and check all four destinations before the first write.
    // A missing portable or stale output cannot leave a partial approved set.
    for (dir, name) in [
        (nsis, setup.clone()),
        (nsis, format!("{setup}.blockmap")),
        (portable, format!("Rel.AI-MCP-Portable-{version}.exe")),
        (nsis, "latest.yml".to_owned()),
    ] {
        let source = dir.join(&name);
        let target = output.join(name);
        let previous = observe(&target)?;
        let file = open_input(&source)?;
        let stamp = identity(&file)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.len() == 0 {
            return Err("expected nonempty Windows staging artifact".into());
        }
        #[cfg(unix)]
        if std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
            return Err("expected a single-link staging artifact".into());
        }
        if previous == Some(stamp) {
            return Err("Windows dist must not replace its own input".into());
        }
        inputs.push((source, file, stamp, meta.len(), target, previous));
    }
    // Each file is renamed only after its bytes match. Keep latest.yml last.
    let tmp = output.join(format!(".collect-{}.tmp", std::process::id()));
    for (source, file, stamp, size, target, previous) in &inputs {
        windows_backend::write_staged(&tmp, target, previous.is_some(), |out| {
            if io::copy(&mut file.take(size.saturating_add(1)), out)? != *size {
                return Err("Windows artifact changed during collection".into());
            }
            out.sync_all()?;
            if digest(file, *size)? != digest(out, *size)?
                || identity(file)? != *stamp
                || identity(&open_input(source)?)? != *stamp
            {
                return Err("Windows artifact changed during collection".into());
            }
            if observe(target)? != *previous {
                return Err("Windows output changed before replacement".into());
            }
            Ok(())
        })?;
    }
    Ok(())
}

fn digest(mut file: &File, size: u64) -> Result<[u8; 32]> {
    file.rewind()?;
    let mut hash = Sha256::new();
    if io::copy(&mut file.take(size.saturating_add(1)), &mut hash)? != size {
        return Err("invalid Windows artifact size during collection".into());
    }
    Ok(hash.finalize().into())
}

/// Copy only the packaged application's GitHub publish settings, never the
/// target-specific publish override that disables the external feed writer.
pub(super) fn stage_config(app: &Path, version: &Version, manifest: &Path) -> Result<()> {
    let yaml = github_yaml(version, manifest, false)?;
    let mut output = File::create_new(app.join("resources").join("app-update.yml"))?;
    output.write_all(yaml.as_bytes())?;
    output.sync_all()?;
    Ok(())
}

// The AppImage must be sealed before the optional stock DEB may select
// DebUpdater. Never replace a staged YAML, or inherit a package-type marker.
pub(super) fn stage_linux_config(
    app: &Path,
    version: &Version,
    manifest: &Path,
    deb: bool,
) -> Result<()> {
    let yaml = github_yaml(version, manifest, true)?;
    let resources = app.join("resources");
    if !app.symlink_metadata()?.is_dir() || !resources.symlink_metadata()?.is_dir() {
        return Err("expected a private Linux staging directory".into());
    }
    let config = resources.join("app-update.yml");
    let marker = resources.join("package-type");
    if !deb {
        match marker.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err("unexpected package-type before AppImage packaging".into()),
        }
        let mut output = File::create_new(config)?;
        output.write_all(yaml.as_bytes())?;
        output.sync_all()?;
        return Ok(());
    }

    let input = open_input(&config)?;
    let before = identity(&input)?;
    if !input.metadata()?.is_file() || input.metadata()?.len() != yaml.len() as u64 {
        return Err("expected the staged Linux updater configuration".into());
    }
    let mut staged = Vec::new();
    (&input)
        .take(yaml.len() as u64 + 1)
        .read_to_end(&mut staged)?;
    if staged != yaml.as_bytes()
        || before != identity(&input)?
        || before != identity(&open_input(&config)?)?
    {
        return Err("Linux updater configuration changed before DEB packaging".into());
    }
    let mut output = File::create_new(marker)?;
    output.write_all(b"deb")?;
    output.sync_all()?;
    Ok(())
}

fn github_yaml(version: &Version, manifest: &Path, linux: bool) -> Result<String> {
    let platform = if linux { "Linux" } else { "Windows" };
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
        return Err(format!("{platform} package identity changed").into());
    }
    let name = package["name"]
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| format!("package name is required for the {platform} updater cache"))?;
    if linux
        && ["linux", "appImage", "deb"]
            .iter()
            .any(|key| package["build"][*key].get("publish") != Some(&Value::Null))
    {
        return Err("the Linux builder must not generate updater configuration or feeds".into());
    }
    let publish = &package["build"]["publish"];
    let provider = publish
        .get(0)
        .unwrap_or(publish)
        .as_object()
        .filter(|config| config.get("provider").and_then(Value::as_str) == Some("github"))
        .ok_or_else(|| {
            format!("{platform} automatic updates require a GitHub publish configuration")
        })?;
    let mut yaml = String::new();
    // The pinned Linux packager resolved owner and repo *before* provider.
    let keys = if linux {
        ["owner", "repo", "provider", "releaseType"]
    } else {
        ["provider", "owner", "repo", "releaseType"]
    };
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
    Ok(yaml)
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

// Re-open the exact promoted inputs. Do not regenerate the feed here:
// the fetched metadata and sidecar must describe this installer as-is.
pub(super) fn verify_feed(dir: &Path, version: &Version) -> Result<()> {
    let setup = super::Artifact::inspect(dir, format!("Rel.AI-MCP-Setup-{version}.exe"))?;
    let date = super::verify_single_feed(dir, version, &setup, "latest.yml", "Windows")?;
    // The shared prefix check established fixed-width ASCII UTC fields.
    // The packaged client's Date.toISOString() also rejects invalid dates.
    time::Date::from_calendar_date(
        date[..4].parse()?,
        time::Month::try_from(date[5..7].parse::<u8>()?)?,
        date[8..10].parse()?,
    )?;
    time::Time::from_hms_milli(
        date[11..13].parse()?,
        date[14..16].parse()?,
        date[17..19].parse()?,
        date[20..23].parse()?,
    )?;
    Ok(())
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
    let map = open_input(&path)
        .map_err(|error| format!("Windows installer blockmap is missing or unreadable: {error}"))?;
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
    // verify_map requires one v2 file, offset zero, positive integral
    // sizes totaling the held PE size and one 18-byte digest per chunk.
    let parsed = verify_map(&json, size)?;
    let entry = &parsed["files"][0];
    let sizes = entry["sizes"].as_array().ok_or("missing block sizes")?;
    let sums = entry["checksums"]
        .as_array()
        .ok_or("missing block checksums")?;
    let mut buffer = vec![0; 1024 * 1024];
    file.rewind()?;
    for (length, expected) in sizes.iter().zip(sums) {
        let n = length.as_u64().ok_or("invalid Windows block size")?;
        let chunk = buffer
            .get_mut(..usize::try_from(n)?)
            .ok_or("oversized Windows installer block")?;
        file.read_exact(chunk)?;
        // BLAKE2b configured for 144 bits, not a truncated 512-bit digest.
        if STANDARD.encode(Blake2b::<U18>::digest(chunk))
            != expected.as_str().ok_or("missing block checksum")?
        {
            return Err(
                "Windows differential block map does not describe the final installer".into(),
            );
        }
    }
    if before != identity(&map)? || before != identity(&open_input(&path)?)? {
        return Err("Windows installer block map changed during verification".into());
    }
    Ok(())
}
