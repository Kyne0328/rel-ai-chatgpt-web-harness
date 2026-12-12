//! Build the Linux updater feed from the final, immutable staging artifacts.
//! This build-time tool never modifies a package or contacts a provider.
use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::bufread::DeflateDecoder;
use semver::Version;
use serde_json::Value;
use sha2::{Digest, Sha512};
use std::{
    env,
    error::Error,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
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
    let map: Value = serde_json::from_slice(&json)?;
    let [entry] = map["files"]
        .as_array()
        .ok_or("missing block map files")?
        .as_slice()
    else {
        return Err("expected a single AppImage block map entry".into());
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
        return Err("block map does not describe the complete AppImage".into());
    }
    Ok(length)
}

fn identity(meta: &Metadata) -> (u64, u64, u64, i64, i64) {
    (
        meta.dev(),
        meta.ino(),
        meta.len(),
        meta.ctime(),
        meta.ctime_nsec(),
    )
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
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)?;
        let before = file.metadata()?;
        if !before.is_file() || before.len() == 0 {
            return Err("expected a nonempty regular Linux artifact".into());
        }
        let block_map = if name.ends_with(".AppImage") {
            Some(block_map_size(&mut file, before.len())?)
        } else {
            None
        };
        file.rewind()?;
        let mut digest = Sha512::new();
        let size = io::copy(&mut file, &mut digest)?;
        if before.len() != size
            || identity(&before) != identity(&file.metadata()?)
            || identity(&before) != identity(&fs::symlink_metadata(path)?)
        {
            return Err("Linux updater input changed while hashing".into());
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

fn generate(dir: &Path, version: &Version, include_deb: bool) -> Result<()> {
    let stem = format!("Rel.AI-MCP-{version}-linux-x64");
    let image = Artifact::inspect(dir, format!("{stem}.AppImage"))?;
    let mut contents = format!("version: {version}\nfiles:\n{}", image.entry());
    // Only the combined local/stock-CI package still includes an Electron DEB.
    // The independent native DEB never enters the ordinary release feed.
    if include_deb {
        contents.push_str(&Artifact::inspect(dir, format!("{stem}.deb"))?.entry());
    }
    let now = OffsetDateTime::now_utc();
    contents.push_str(&format!(
        "path: {}\nsha512: {}\nreleaseDate: '{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z'\n",
        image.name,
        image.sha512,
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
    let mut output = File::create_new(dir.join("latest-linux.yml"))?;
    output.write_all(contents.as_bytes())?;
    output.sync_all()?;
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let include_deb = match args.as_slice() {
        [_, _] => false,
        [_, _, flag] if flag == "--include-deb" => true,
        _ => return Err("usage: relai-appimage-feed DIRECTORY VERSION [--include-deb]".into()),
    };
    let version = Version::parse(args[1].to_str().ok_or("invalid release version")?)?;
    generate(Path::new(&args[0]), &version, include_deb)?;
    println!("RELAI_LINUX_UPDATER_FEED=rust version={version} include-deb={include_deb}");
    Ok(())
}
