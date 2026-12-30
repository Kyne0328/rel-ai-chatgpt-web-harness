//! Build the platform updater feed from the final, immutable staging artifacts.
//! Also stage client configuration before packaging, without network access.
#[cfg(target_os = "linux")]
mod linux_backend;
#[cfg(target_os = "linux")]
mod linux_collect;
#[cfg(target_os = "linux")]
mod linux_probe;
#[cfg(unix)]
mod mac_dmg;
mod manifests;
mod nsis;
mod provenance;
mod sbom;
#[cfg(windows)]
mod windows_archives;
mod windows_backend;
mod windows_portable;

use base64::{Engine, engine::general_purpose::STANDARD};
use blake2::{Blake2b, digest::consts::U18};
use flate2::bufread::DeflateDecoder;
use semver::Version;
use serde_json::Value;
use sha2::{Digest, Sha512};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::{
    env,
    error::Error,
    fs::{File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
};
use time::OffsetDateTime;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const MAX_MAP: u32 = 4 * 1024 * 1024;
const MAX_JSON: u64 = 16 * 1024 * 1024;

fn block_map_size(file: &mut File, size: u64) -> Result<u32> {
    // electron-updater downloads an embedded raw-DEFLATE v2 map followed by
    // its big-endian byte length. The length excludes the four-byte trailer.
    let mut header = [0; 20];
    file.read_exact(&mut header)?;
    if &header[..11] != b"\x7fELF\x02\x01\x01\x00AI\x02" || header[18..20] != [62, 0] {
        return Err("expected a Linux x64 Type 2 AppImage".into());
    }
    file.seek(SeekFrom::End(-4))?;
    let mut trailer = [0; 4];
    file.read_exact(&mut trailer)?;
    let length = u32::from_be_bytes(trailer);
    if !(1..=MAX_MAP).contains(&length) || u64::from(length) + 4 + header.len() as u64 >= size {
        return Err("invalid AppImage block map length".into());
    }
    let body = size - 4 - u64::from(length);
    file.seek(SeekFrom::Start(body))?;
    let mut data = vec![0; length as usize];
    file.read_exact(&mut data)?;
    let mut decoder = DeflateDecoder::new(data.as_slice());
    let mut json = Vec::new();
    decoder.by_ref().take(MAX_JSON + 1).read_to_end(&mut json)?;
    if json.len() as u64 > MAX_JSON || decoder.total_in() != u64::from(length) {
        return Err("invalid embedded AppImage block map".into());
    }
    verify_map(
        file,
        &json,
        body,
        "AppImage differential block map does not describe the final archive",
    )?;
    Ok(length)
}

fn verify_map(file: &mut File, json: &[u8], body: u64, mismatch: &'static str) -> Result<()> {
    let map: Value = serde_json::from_slice(json)?;
    let [entry] = map["files"]
        .as_array()
        .ok_or("missing block map files")?
        .as_slice()
    else {
        return Err("expected a single updater block map entry".into());
    };
    let sizes = entry["sizes"].as_array().ok_or("missing block sizes")?;
    let checksums = entry["checksums"]
        .as_array()
        .ok_or("missing block checksums")?;
    let covered = sizes.iter().try_fold(0_u64, |total, value| {
        total.checked_add(value.as_u64().filter(|n| *n > 0)?)
    });
    if map["version"] != "2"
        || entry["name"] != "file"
        || entry["offset"] != 0
        || sizes.len() != checksums.len()
        || covered != Some(body)
        || !checksums.iter().all(|v| {
            v.as_str()
                .is_some_and(|s| s.len() == 24 && STANDARD.decode(s).is_ok_and(|b| b.len() == 18))
        })
    {
        return Err("block map does not describe the complete artifact".into());
    }
    // Verify the ordered chunks from the same handle used for the full SHA-512.
    // For an AppImage these cover only the body, not the embedded map/trailer;
    // for NSIS they cover the whole installer. Respect each producer's boundaries.
    let mut buffer = vec![0; 1024 * 1024];
    file.rewind()?;
    for (length, expected) in sizes.iter().zip(checksums) {
        let n = length.as_u64().ok_or("invalid updater block size")?;
        let chunk = buffer
            .get_mut(..usize::try_from(n)?)
            .ok_or("oversized updater block")?;
        file.read_exact(chunk)?;
        // BLAKE2b configured for 144 bits, not a truncated 512-bit digest.
        if STANDARD.encode(Blake2b::<U18>::digest(chunk))
            != expected.as_str().ok_or("missing block checksum")?
        {
            return Err(mismatch.into());
        }
    }
    Ok(())
}

#[cfg(unix)]
fn open_input(path: &Path) -> Result<File> {
    Ok(OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?)
}

#[cfg(windows)]
fn open_input(path: &Path) -> Result<File> {
    open_windows_file(path, false)
}

#[cfg(windows)]
fn open_windows_file(path: &Path, replacement: bool) -> Result<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
        FILE_SHARE_READ,
    };
    // Hold each final artifact against replacement and modification while
    // reading it, including during independent sidecar-map verification.
    // A reader can succeed on a locked previous latest.yml even though the
    // final rename would fail. Probe DELETE sharing before copying any file;
    // never set a disposition or write through this observation handle.
    let mut options = OpenOptions::new();
    options.read(true);
    if replacement {
        options.access_mode(FILE_GENERIC_READ | DELETE);
    }
    let file = options
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err("expected an ordinary non-reparse staging artifact".into());
    }
    if replacement && meta.permissions().readonly() {
        return Err("read-only Windows dist output".into());
    }
    Ok(file)
}

#[cfg(windows)]
type ArtifactIdentity = (u32, u32, u32, u64, u64);
#[cfg(unix)]
type ArtifactIdentity = (u64, u64, u64, i64, i64);

#[cfg(windows)]
fn identity(file: &File) -> Result<ArtifactIdentity> {
    use std::os::windows::{fs::MetadataExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file stays open throughout; info is an initialized OS record.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    if info.nNumberOfLinks != 1 {
        return Err("expected a single-link staging artifact".into());
    }
    let meta = file.metadata()?;
    Ok((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
        meta.len(),
        meta.last_write_time(),
    ))
}

#[cfg(unix)]
fn identity(file: &File) -> Result<ArtifactIdentity> {
    let meta = file.metadata()?;
    Ok((
        meta.dev(),
        meta.ino(),
        meta.len(),
        meta.ctime(),
        meta.ctime_nsec(),
    ))
}

struct Artifact {
    name: String,
    sha512: String,
    size: u64,
    block_map: Option<u32>,
}

impl Artifact {
    fn inspect(dir: &Path, name: String) -> Result<Self> {
        let path = dir.join(&name);
        let mut file = open_input(&path)?;
        let before = identity(&file)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.len() == 0 {
            return Err("expected a nonempty regular updater artifact".into());
        }
        let block_map = if name.ends_with(".AppImage") {
            Some(block_map_size(&mut file, meta.len())?)
        } else {
            if name.ends_with(".exe") {
                nsis::check(dir, &name, &mut file, meta.len())?;
            }
            None
        };
        file.rewind()?;
        let mut digest = Sha512::new();
        let size = io::copy(&mut file, &mut digest)?;
        if meta.len() != size
            || before != identity(&file)?
            || before != identity(&open_input(&path)?)?
        {
            return Err("updater input changed while hashing".into());
        }
        Ok(Self {
            name,
            sha512: STANDARD.encode(digest.finalize()),
            size,
            block_map,
        })
    }

    fn entry(&self) -> String {
        let mut entry = format!(
            "  - url: {}\n    sha512: {}\n    size: {}\n",
            self.name, self.sha512, self.size
        );
        if let Some(length) = self.block_map {
            entry.push_str(&format!("    blockMapSize: {length}\n"));
        }
        entry
    }
}

enum Target {
    Linux { include_deb: bool },
    WindowsNsis,
    MacDmg,
    ReleaseManifests,
}

// Both already-verified release DMGs are present only at final assembly.
// Keep the legacy Intel primary, the exact architecture order, and no date.
// Unlike a fresh packager staging directory, release assembly may be rerun;
// replace the previous feed only after both inputs and all output bytes pass.
fn mac_feed_contents(dir: &Path, version: &Version) -> Result<String> {
    let intel = Artifact::inspect(dir, format!("Rel.AI-MCP-{version}-mac-x64.dmg"))?;
    let arm = Artifact::inspect(dir, format!("Rel.AI-MCP-{version}-mac-arm64.dmg"))?;
    Ok(format!(
        "version: {version}\nfiles:\n{}{}path: {}\nsha512: {}\n",
        intel.entry(),
        arm.entry(),
        intel.name,
        intel.sha512
    ))
}

// Reopen the final pair after manifest generation. This is a read-only check:
// a changed or incomplete feed must fail assembly, never be regenerated here.
fn verify_mac_feed(dir: &Path, version: &Version) -> Result<()> {
    let expected = mac_feed_contents(dir, version)?;
    let path = dir.join("latest-mac.yml");
    let mut input = open_input(&path)?;
    let before = identity(&input)?;
    if !input.metadata()?.is_file() {
        return Err("macOS feed is not a regular file".into());
    }
    let mut raw = Vec::new();
    Read::by_ref(&mut input)
        .take(expected.len() as u64 + 1)
        .read_to_end(&mut raw)?;
    if raw != expected.as_bytes()
        || before != identity(&input)?
        || before != identity(&open_input(&path)?)?
    {
        return Err("macOS feed does not describe the exact DMG pair".into());
    }
    Ok(())
}

// Only fixed release roles reach this function. Replace an existing generated
// file, never an input, and never follow a link at the destination.
fn write_assembled(dir: &Path, name: &'static str, contents: &[u8]) -> Result<()> {
    let target = dir.join(name);
    match target.symlink_metadata() {
        Ok(meta) if !meta.is_file() => return Err("expected a regular assembly output".into()),
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    let temporary = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let mut output = File::create_new(&temporary)?;
    let result = (|| {
        output.write_all(contents)?;
        output.sync_all()?;
        drop(output);
        std::fs::rename(&temporary, target)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    result?;
    Ok(())
}

fn updater_prefix(version: &Version, image: &Artifact) -> String {
    format!("version: {version}\nfiles:\n{}", image.entry())
}

fn updater_selection(image: &Artifact) -> String {
    format!("path: {}\nsha512: {}\n", image.name, image.sha512)
}

// Both the ordinary AppImage-only release and private mounted candidate
// use the same single-artifact producer. This checks bytes, not native role
// or publication authority. The local dual AppImage + DEB feed is distinct.
fn verify_linux_appimage_feed(dir: &Path, version: &Version) -> Result<()> {
    let image = Artifact::inspect(dir, format!("Rel.AI-MCP-{version}-linux-x64.AppImage"))?;
    verify_single_feed(dir, version, &image, "latest-linux.yml", "AppImage")?;
    Ok(())
}

// The public single-artifact feeds have exactly the producer's prefix and
// legacy selection. Never combine a matching files[] digest with a different
// top-level object, install policy, extra entry or sibling release role.
fn verify_single_feed(
    dir: &Path,
    version: &Version,
    image: &Artifact,
    metadata: &str,
    label: &str,
) -> Result<String> {
    let path = dir.join(metadata);
    let mut input = open_input(&path)?;
    let before = identity(&input)?;
    let mut raw = String::new();
    if !input.metadata()?.is_file() {
        return Err(format!("{label} feed is not a regular file").into());
    }
    Read::by_ref(&mut input)
        .take(16 * 1024 + 1)
        .read_to_string(&mut raw)?;
    let expected = updater_prefix(version, image) + &updater_selection(image);
    let date = raw
        .strip_prefix(&expected)
        .and_then(|rest| rest.strip_prefix("releaseDate: '"))
        .and_then(|rest| rest.strip_suffix("'\n"))
        .ok_or_else(|| format!("{label} feed does not describe the exact artifact"))?;
    let pattern = b"0000-00-00T00:00:00.000Z";
    if raw.len() > 16 * 1024
        || date.len() != pattern.len()
        || !date.bytes().zip(pattern).all(|(actual, expected)| {
            if *expected == b'0' {
                actual.is_ascii_digit()
            } else {
                actual == *expected
            }
        })
        || before != identity(&input)?
        || before != identity(&open_input(&path)?)?
    {
        return Err(format!("invalid or changed {label} feed").into());
    }
    Ok(date.to_owned())
}

fn generate(dir: &Path, version: &Version, target: &Target) -> Result<()> {
    let stem = format!("Rel.AI-MCP-{version}-linux-x64");
    let (name, metadata) = match target {
        Target::Linux { .. } => (format!("{stem}.AppImage"), "latest-linux.yml"),
        Target::WindowsNsis => (format!("Rel.AI-MCP-Setup-{version}.exe"), "latest.yml"),
        Target::MacDmg => {
            let contents = mac_feed_contents(dir, version)?;
            return write_assembled(dir, "latest-mac.yml", contents.as_bytes());
        }
        Target::ReleaseManifests => return manifests::generate(dir, version),
    };
    let image = Artifact::inspect(dir, name)?;
    let mut contents = updater_prefix(version, &image);
    // Only the combined local/stock-CI package still includes an Electron DEB.
    // The independent native DEB never enters the ordinary release feed.
    if matches!(target, Target::Linux { include_deb: true }) {
        contents.push_str(&Artifact::inspect(dir, format!("{stem}.deb"))?.entry());
    }
    let now = OffsetDateTime::now_utc();
    contents.push_str(&updater_selection(&image));
    contents.push_str(&format!(
        "releaseDate: '{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z'\n",
        now.year(),
        now.month() as u8,
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
        now.millisecond()
    ));
    // The caller promotes this private staging directory only on success.
    // A second producer (or stale metadata) must fail, not silently win.
    let mut output = File::create_new(dir.join(metadata))?;
    output.write_all(contents.as_bytes())?;
    output.sync_all()?;
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let target = match args.as_slice() {
        [dir, version, flag] if flag == "--verify-macos-feed" => {
            let version = Version::parse(version.to_str().ok_or("invalid release version")?)?;
            verify_mac_feed(Path::new(dir), &version)?;
            println!("RELAI_MACOS_UPDATER_PREFLIGHT=rust version={version} arches=x64,arm64");
            return Ok(());
        }
        [dir, version, flag] if flag == "--verify-windows-feed" => {
            let version = Version::parse(version.to_str().ok_or("invalid release version")?)?;
            nsis::verify_feed(Path::new(dir), &version)?;
            println!("RELAI_WINDOWS_UPDATER_PREFLIGHT=rust version={version}");
            return Ok(());
        }
        [dir, version, flag] if flag == "--verify-appimage-feed" => {
            let version = Version::parse(version.to_str().ok_or("invalid release version")?)?;
            verify_linux_appimage_feed(Path::new(dir), &version)?;
            println!("RELAI_LINUX_UPDATER_PREFLIGHT=rust version={version}");
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        [dir, version, flag] if flag == "--verify-native-appimage-feed" => {
            let version = Version::parse(version.to_str().ok_or("invalid release version")?)?;
            if !version.pre.is_empty() || !version.build.is_empty() {
                return Err("native AppImage release input requires a stable version".into());
            }
            return verify_linux_appimage_feed(Path::new(dir), &version);
        }

        #[cfg(target_os = "linux")]
        [flag, args @ ..] if flag == "--linux-collect" => {
            let [root, version, mode @ ..] = args else {
                return Err("expected a Linux release stage and version".into());
            };
            let include_deb = match mode {
                [] => false,
                [option] if option == "--include-deb" => true,
                _ => return Err("unexpected Linux collection mode".into()),
            };
            let version = Version::parse(version.to_str().ok_or("invalid release version")?)?;
            linux_collect::collect(Path::new(root), &version, include_deb)?;
            println!(
                "RELAI_LINUX_ARTIFACT_COLLECTION=rust version={version} include-deb={include_deb}"
            );
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        [flag, args @ ..] if flag == "--linux-system-git-probe" => {
            let [root, sha] = args else {
                return Err("expected a Linux release stage and probe digest".into());
            };
            let digest = sha.to_str().ok_or("invalid probe digest")?;
            linux_probe::stage(Path::new(root), digest)?;
            println!("RELAI_LINUX_SYSTEM_GIT_PROBE=rust sha256={digest}");
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        [flag, root, sha] if flag == "--linux-desktop-backend" => {
            let digest = sha.to_str().ok_or("invalid backend digest")?;
            println!("{}", linux_backend::stage(Path::new(root), digest)?);
            return Ok(());
        }
        [mode] if mode == "--shipped-sbom" => return sbom::run(),
        #[cfg(unix)]
        [mode, ..]
            if mode == "--mac-dmg-stage"
                || mode == "--mac-service-stage"
                || mode == "--mac-dmg-sbom"
                || mode == "--verify-mac-dmg-sbom" =>
        {
            return mac_dmg::run(&args);
        }
        #[cfg(windows)]
        [flag, args @ ..] if flag == "--windows-release-stage" => {
            return windows_archives::run(windows_archives::Build::ReleaseStage, args);
        }
        #[cfg(windows)]
        [flag, args @ ..] if flag == "--windows-unpacked-stage" => {
            return windows_archives::run(windows_archives::Build::UnpackedStage, args);
        }
        #[cfg(windows)]
        [flag, version, args @ ..] if flag == "--windows-archives" => {
            let version = Version::parse(version.to_str().ok_or("invalid release version")?)?;
            return windows_archives::run(windows_archives::Build::Archives(version), args);
        }
        [flag, args @ ..] if flag == "--windows-current-unpacked" => {
            let [staging, slot] = args else {
                return Err("expected a Windows unpacked stage and slot".into());
            };
            let slot = slot.to_str().ok_or("invalid Windows unpacked slot")?;
            windows_portable::current(Path::new(staging), slot)?;
            println!(
                "RELAI_WINDOWS_CURRENT_UNPACKED=rust preferred={} marker=2",
                slot == "win-unpacked"
            );
            return Ok(());
        }
        [flag, staging] if flag == "--windows-portable-input" => {
            windows_portable::stage(Path::new(staging))?;
            println!("RELAI_WINDOWS_PORTABLE_INPUT=rust updater=false");
            return Ok(());
        }
        #[cfg(windows)]
        [flag, rest @ ..] if flag == "--windows-build-desktop-backend" => {
            if !rest.is_empty() {
                return Err("Windows backend build accepts no arguments".into());
            }
            println!("{}", windows_backend::build()?);
            return Ok(());
        }
        [flag, root, sha] if flag == "--windows-desktop-backend" => {
            let digest = sha.to_str().ok_or("invalid backend digest")?;
            println!("{}", windows_backend::stage(Path::new(root), digest)?);
            return Ok(());
        }
        [resources, version, flag] if flag == "--windows-provenance" => {
            let version = Version::parse(version.to_str().ok_or("invalid build version")?)?;
            provenance::write(
                Path::new(resources),
                &version,
                provenance::Platform::Windows,
            )?;
            println!("RELAI_WINDOWS_BUILD_PROVENANCE=rust version={version}");
            return Ok(());
        }
        [resources, version, flag] if flag == "--linux-provenance" => {
            let version = Version::parse(version.to_str().ok_or("invalid build version")?)?;
            provenance::write(Path::new(resources), &version, provenance::Platform::Linux)?;
            println!("RELAI_LINUX_BUILD_PROVENANCE=rust version={version}");
            return Ok(());
        }
        [app, version, flag, manifest] if flag == "--windows-config" => {
            let version = Version::parse(version.to_str().ok_or("invalid release version")?)?;
            nsis::stage_config(Path::new(app), &version, Path::new(manifest))?;
            println!("RELAI_WINDOWS_UPDATER_CONFIG=rust version={version}");
            return Ok(());
        }
        [app, version, flag, manifest]
            if flag == "--linux-config" || flag == "--linux-deb-config" =>
        {
            let version = Version::parse(version.to_str().ok_or("invalid release version")?)?;
            let deb = flag == "--linux-deb-config";
            nsis::stage_linux_config(Path::new(app), &version, Path::new(manifest), deb)?;
            let client = if deb { "DebUpdater" } else { "AppImageUpdater" };
            println!("RELAI_LINUX_UPDATER_CONFIG=rust version={version} client={client}");
            return Ok(());
        }
        [staging, version, flag] if flag == "--windows-dist" => {
            let version = Version::parse(version.to_str().ok_or("invalid release version")?)?;
            nsis::dist(Path::new(staging), &version)?;
            println!("RELAI_WINDOWS_DIST=rust files=4 metadata-last=true version={version}");
            return Ok(());
        }
        [staging, version, flag] if flag == "--windows-collect" => {
            let version = Version::parse(version.to_str().ok_or("invalid release version")?)?;
            nsis::collect(Path::new(staging), &version)?;
            println!("RELAI_WINDOWS_COLLECTION=rust files=4 version={version}");
            return Ok(());
        }
        [_, _] => Target::Linux { include_deb: false },
        [_, _, flag] if flag == "--include-deb" => Target::Linux { include_deb: true },
        [_, _, flag] if flag == "--windows-nsis" => Target::WindowsNsis,
        [_, _, flag] if flag == "--macos-dmg" => Target::MacDmg,
        [_, _, flag] if flag == "--release-manifests" => Target::ReleaseManifests,
        _ => {
            return Err(
                "usage: relai-appimage-feed --shipped-sbom | --linux-collect STAGING VERSION [--include-deb] | --linux-system-git-probe STAGING SHA256 | --linux-desktop-backend ROOT SHA256 | --windows-build-desktop-backend | --windows-desktop-backend ROOT SHA256 | --windows-portable-input STAGING | --windows-current-unpacked STAGING SLOT | --windows-release-stage STAGING NODE BUILDER [OPTIONS] | --windows-unpacked-stage TARGET NODE BUILDER [OPTIONS] | --windows-archives VERSION STAGING NODE BUILDER [OPTIONS] | --mac-dmg-sbom DMG VERSION ARCH APP SHA256 PLIST_SHA256 | --verify-mac-dmg-sbom DMG VERSION ARCH RECEIPT | DIRECTORY VERSION [--verify-macos-feed|--verify-windows-feed|--verify-appimage-feed|--verify-native-appimage-feed|--include-deb|--windows-nsis|--windows-collect|--windows-dist|--macos-dmg|--release-manifests|--windows-provenance|--linux-provenance|--windows-config MANIFEST|--linux-config MANIFEST|--linux-deb-config MANIFEST]"
                    .into(),
            );
        }
    };
    let version = Version::parse(args[1].to_str().ok_or("invalid release version")?)?;
    generate(Path::new(&args[0]), &version, &target)?;
    match target {
        Target::Linux { include_deb } => {
            println!("RELAI_LINUX_UPDATER_FEED=rust version={version} include-deb={include_deb}")
        }
        Target::WindowsNsis => {
            println!("RELAI_WINDOWS_UPDATER_FEED=rust version={version} nsis=true")
        }
        Target::MacDmg => {
            println!("RELAI_MACOS_UPDATER_FEED=rust version={version} arches=x64,arm64")
        }
        Target::ReleaseManifests => {
            println!("RELAI_RELEASE_MANIFESTS=rust version={version}")
        }
    }
    Ok(())
}
