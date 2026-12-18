use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

struct StockPin {
    version: StockVersion,
    schema: u32,
    bytes: usize,
    sha256: &'static str,
    files: usize,
    directories: usize,
}

const STOCK_PINS: [StockPin; 2] = [
    StockPin {
        version: StockVersion::V1_2_0,
        schema: 1,
        bytes: 2_947_031,
        sha256: "c07c671720ae07946f6e9cf2b6281032598bf10c3471fd19b46d977011988c2e",
        files: 12_896,
        directories: 2_436,
    },
    StockPin {
        version: StockVersion::V1_3_0,
        schema: 2,
        bytes: 2_795_803,
        sha256: "e22524ff7a0c64b6f80bfddd04a9210f4f9ce0b7677669561e07fd4d114693e1",
        files: 12_289,
        directories: 2_310,
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StockVersion {
    V1_2_0,
    V1_3_0,
}

impl StockVersion {
    pub fn version_text(self) -> &'static str {
        match self {
            Self::V1_2_0 => "1.2.0",
            Self::V1_3_0 => "1.3.0",
        }
    }

    pub fn allows_target(self, version: &str) -> bool {
        let minimum = match self {
            Self::V1_2_0 => [1, 2, 0],
            Self::V1_3_0 => [1, 3, 0],
        };
        let mut values = [0; 3];
        let mut parts = version.split('.');
        for value in &mut values {
            let Some(part) = parts.next() else {
                return false;
            };
            if part.is_empty()
                || !part.bytes().all(|b| b.is_ascii_digit())
                || (part.len() > 1 && part.starts_with('0'))
            {
                return false;
            }
            let Ok(n) = part.parse::<u16>() else {
                return false;
            };
            *value = n;
        }
        parts.next().is_none() && values > minimum
    }
}
const REPARSE_POINT: u32 = 0x400;

#[derive(Debug)]
pub enum CheckError {
    InvalidInventory,
    InvalidLayout,
    UnknownMember,
    MissingMember,
    FileMismatch,
    Io(io::Error),
}
impl From<io::Error> for CheckError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Wire {
    schema_version: u32,
    directories: Vec<String>,
    files: Vec<WireFile>,
}
#[derive(Deserialize)]
struct WireFile {
    path: String,
    size: u64,
    sha256: String,
}

#[cfg(windows)]
pub mod activate;
#[cfg(windows)]
pub mod registration;
#[cfg(windows)]
pub mod retirement;

pub struct Inventory {
    directories: BTreeSet<String>,
    files: BTreeMap<String, (u64, String)>,
}

/// The predecessor identity comes only from a pinned byte digest, not from a
/// registry value, a caller version, or an inventory's self-description.
pub struct StockInventory {
    version: StockVersion,
    ownership: Inventory,
}

impl StockInventory {
    pub fn version(&self) -> StockVersion {
        self.version
    }

    pub fn ownership(&self) -> &Inventory {
        &self.ownership
    }
}

pub fn read_stock_inventory(path: &Path) -> Result<StockInventory, CheckError> {
    use std::io::Read;
    let file = open_file_no_reparse(path)?;
    let size = file.metadata()?.len();
    let pin = STOCK_PINS
        .iter()
        .find(|pin| pin.bytes as u64 == size)
        .ok_or(CheckError::InvalidInventory)?;
    let mut raw = Vec::with_capacity(pin.bytes);
    file.take((pin.bytes + 1) as u64).read_to_end(&mut raw)?;
    if raw.len() != pin.bytes || format!("{:x}", Sha256::digest(&raw)) != pin.sha256 {
        return Err(CheckError::InvalidInventory);
    }
    let ownership = parse_schema(&raw, pin.schema)?;
    if ownership.files.len() != pin.files || ownership.directories.len() != pin.directories {
        return Err(CheckError::InvalidInventory);
    }
    Ok(StockInventory {
        version: pin.version,
        ownership,
    })
}

/// A build-time digest from the native installer authenticates this receipt.
#[cfg(windows)]
pub fn read_native_inventory(path: &Path, digest: &str) -> Result<Inventory, CheckError> {
    use std::io::Read;
    const MAX_BYTES: u64 = 8 * 1024 * 1024;
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return Err(CheckError::InvalidInventory);
    }
    let file = open_file_no_reparse(path)?;
    if file.metadata()?.len() > MAX_BYTES {
        return Err(CheckError::InvalidInventory);
    }
    let mut raw = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut raw)?;
    if raw.len() as u64 > MAX_BYTES || format!("{:x}", Sha256::digest(&raw)) != digest {
        return Err(CheckError::InvalidInventory);
    }
    let receipt = parse(&raw)?;
    for path in [
        "rel.ai mcp.exe",
        "uninstall rel.ai mcp.exe",
        "mcp/relai-mcp.exe",
        "resources/node-runtime/node.exe",
        "resources/bin/rel-ai-mcp-http.js",
    ] {
        if !receipt.files.contains_key(path) {
            return Err(CheckError::InvalidInventory);
        }
    }
    if receipt.files.contains_key("resources/app.asar") {
        return Err(CheckError::InvalidInventory);
    }
    Ok(receipt)
}

// This opt-in fixture always authenticates the old inventory against a
// pin compiled by its same-run build. No caller-supplied predecessor hash.
#[cfg(all(windows, feature = "native-predecessor-fixture"))]
pub struct NativeFixturePredecessor(Inventory);

#[cfg(all(windows, feature = "native-predecessor-fixture"))]
impl NativeFixturePredecessor {
    pub const VERSION: &'static str = "1.3.65535";
    pub const TARGET: &'static str = "1.4.0";

    pub fn read(path: &Path) -> Result<Self, CheckError> {
        let digest = option_env!("RELAI_NATIVE_PREDECESSOR_FIXTURE_SHA256")
            .ok_or(CheckError::InvalidInventory)?;
        read_native_inventory(path, digest).map(Self)
    }

    fn ownership(&self) -> &Inventory {
        &self.0
    }
}

fn path_key(text: &str) -> Option<String> {
    fn safe_part(part: &str) -> bool {
        let stem = part
            .split('.')
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase();
        !part.is_empty()
            && !part.ends_with(['.', ' '])
            && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            && !matches!(
                stem.as_bytes(),
                [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
            )
    }
    if !text.is_ascii()
        || text.len() > 200
        || text
            .bytes()
            .any(|c| c < 32 || matches!(c, b'\\' | b':' | b'<' | b'>' | b'"' | b'|' | b'?' | b'*'))
        || !text.split('/').all(safe_part)
    {
        return None;
    }
    Some(text.to_ascii_lowercase())
}

#[cfg(any(windows, test))]
fn parse(raw: &[u8]) -> Result<Inventory, CheckError> {
    parse_schema(raw, 1)
}

fn parse_schema(raw: &[u8], schema: u32) -> Result<Inventory, CheckError> {
    let data: Wire = serde_json::from_slice(raw).map_err(|_| CheckError::InvalidInventory)?;
    if data.schema_version != schema {
        return Err(CheckError::InvalidInventory);
    }
    let mut directories = BTreeSet::new();
    let mut files = BTreeMap::new();
    for dir in data.directories {
        let dir = path_key(&dir).ok_or(CheckError::InvalidInventory)?;
        if !directories.insert(dir) {
            return Err(CheckError::InvalidInventory);
        }
    }
    for file in data.files {
        let path = path_key(&file.path).ok_or(CheckError::InvalidInventory)?;
        if directories.contains(&path)
            || file.sha256.len() != 64
            || !file
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            || files.insert(path, (file.size, file.sha256)).is_some()
        {
            return Err(CheckError::InvalidInventory);
        }
    }
    if directories.iter().chain(files.keys()).any(|name| {
        name.rsplit_once('/')
            .is_some_and(|(parent, _)| !directories.contains(parent))
    }) {
        return Err(CheckError::InvalidInventory);
    }
    Ok(Inventory { directories, files })
}

#[cfg(windows)]
fn is_indirect(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & REPARSE_POINT != 0
}
#[cfg(not(windows))]
fn is_indirect(meta: &fs::Metadata) -> bool {
    let _ = REPARSE_POINT;
    meta.file_type().is_symlink()
}

fn open_file_no_reparse(path: &Path) -> Result<fs::File, CheckError> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        };
        // Inspect the final object without traversal; refuse concurrent writers
        // or replacements until its contents are completely verified.
        options
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .share_mode(FILE_SHARE_READ);
    }
    if is_indirect(&fs::symlink_metadata(path)?) {
        return Err(CheckError::InvalidLayout);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if is_indirect(&meta) || !meta.is_file() {
        return Err(CheckError::InvalidLayout);
    }
    Ok(file)
}

#[cfg(windows)]
fn pin_directory(path: &Path) -> Result<fs::File, CheckError> {
    use windows_sys::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;
    pin_directory_with_access(path, FILE_READ_ATTRIBUTES)
}

#[cfg(windows)]
fn pin_directory_with_access(path: &Path, access: u32) -> Result<fs::File, CheckError> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    let dir = fs::OpenOptions::new()
        .access_mode(access)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = dir.metadata()?;
    if is_indirect(&meta) || !meta.is_dir() {
        return Err(CheckError::InvalidLayout);
    }
    Ok(dir)
}
#[cfg(not(windows))]
fn pin_directory(path: &Path) -> Result<fs::File, CheckError> {
    let meta = fs::symlink_metadata(path)?;
    if is_indirect(&meta) || !meta.is_dir() {
        return Err(CheckError::InvalidLayout);
    }
    Ok(fs::File::open(path)?)
}

/// Hold each directory open until the complete walk has checked its size,
/// digest and membership. This is a read-only prerequisite, not an upgrade.
pub fn verify_tree(root: &Path, inventory: &Inventory) -> Result<(), CheckError> {
    verify_pinned_tree(root, inventory, pin_ancestors(root)?)
}

fn pin_ancestors(root: &Path) -> Result<Vec<fs::File>, CheckError> {
    pin_ancestors_with(root, pin_directory)
}

fn pin_ancestors_with(
    root: &Path,
    pin: impl FnMut(&Path) -> Result<fs::File, CheckError>,
) -> Result<Vec<fs::File>, CheckError> {
    if !root.is_absolute()
        || root
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(CheckError::InvalidLayout);
    }
    let mut ancestors: Vec<_> = root.ancestors().filter(|p| p.is_absolute()).collect();
    ancestors.reverse();
    ancestors.into_iter().map(pin).collect()
}

// The caller holds the root and ancestor pins throughout this walk.
fn verify_pinned_tree(
    root: &Path,
    inventory: &Inventory,
    mut pins: Vec<fs::File>,
) -> Result<(), CheckError> {
    let mut found_files = BTreeSet::new();
    let mut found_dirs = BTreeSet::new();
    let mut pending = vec![(PathBuf::from(root), String::new())];
    while let Some((path, prefix)) = pending.pop() {
        for member in fs::read_dir(&path)? {
            let member = member?;
            let name = member
                .file_name()
                .into_string()
                .map_err(|_| CheckError::InvalidLayout)?;
            let name = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            let key = path_key(&name).ok_or(CheckError::InvalidLayout)?;
            let path = member.path();
            let meta = fs::symlink_metadata(&path)?;
            if is_indirect(&meta) {
                return Err(CheckError::InvalidLayout);
            }
            if meta.is_dir() {
                if !inventory.directories.contains(&key) || !found_dirs.insert(key.clone()) {
                    return Err(CheckError::UnknownMember);
                }
                pins.push(pin_directory(&path)?);
                pending.push((path, key));
                continue;
            }
            let (size, digest) = inventory.files.get(&key).ok_or(CheckError::UnknownMember)?;
            if !found_files.insert(key) || !meta.is_file() {
                return Err(CheckError::UnknownMember);
            }
            let mut file = open_file_no_reparse(&path)?;
            if file.metadata()?.len() != *size {
                return Err(CheckError::FileMismatch);
            }
            let mut sha = Sha256::new();
            if io::copy(&mut file, &mut sha)? != *size || format!("{:x}", sha.finalize()) != *digest
            {
                return Err(CheckError::FileMismatch);
            }
        }
    }
    if found_files.len() != inventory.files.len() || found_dirs.len() != inventory.directories.len()
    {
        return Err(CheckError::MissingMember);
    }
    drop(pins);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);
    pub(crate) struct Fixture(pub(crate) PathBuf);
    impl Fixture {
        pub(crate) fn new() -> Self {
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
                "relai-stock-inventory-test-{}-{id}",
                std::process::id()
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.0.join("extra"));
            let _ = fs::remove_file(self.0.join("payload/item.txt"));
            let _ = fs::remove_dir(self.0.join("payload"));
            let _ = fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn only_the_exact_closed_inventory_is_accepted() {
        let root = Fixture::new();
        fs::create_dir(root.0.join("payload")).unwrap();
        let target = root.0.join("payload/item.txt");
        fs::write(&target, b"abc").unwrap();
        let json = format!(
            r#"{{"schemaVersion":1,"directories":["payload"],"files":[{{"path":"payload/item.txt","size":3,"sha256":"{:x}"}}]}}"#,
            Sha256::digest(b"abc")
        );
        let receipt = parse(json.as_bytes()).unwrap();
        verify_tree(&root.0, &receipt).unwrap();
        fs::write(&target, b"xyz").unwrap();
        assert!(matches!(
            verify_tree(&root.0, &receipt),
            Err(CheckError::FileMismatch)
        ));
        fs::write(&target, b"abc").unwrap();
        fs::write(root.0.join("extra"), b"leave me").unwrap();
        assert!(matches!(
            verify_tree(&root.0, &receipt),
            Err(CheckError::UnknownMember)
        ));
        assert_eq!(fs::read(root.0.join("extra")).unwrap(), b"leave me");
    }

    #[test]
    fn predecessor_requires_a_strictly_newer_bounded_target() {
        for denied in ["1.2.0", "1.1.9", "1.3", "1.2.0-rc1", "1.2.65536", "01.3.0"] {
            assert!(!StockVersion::V1_2_0.allows_target(denied));
        }
        assert!(StockVersion::V1_2_0.allows_target("1.2.1"));
        assert!(StockVersion::V1_2_0.allows_target("1.3.0"));
        assert!(!StockVersion::V1_3_0.allows_target("1.3.0"));
        assert!(StockVersion::V1_3_0.allows_target("1.3.1"));
        assert!(StockVersion::V1_3_0.allows_target("1.10.0"));
    }

    #[cfg(unix)]
    #[test]
    fn redirected_content_refuses_the_entire_closed_tree() {
        let root = Fixture::new();
        let outside = Fixture::new();
        let content = outside.0.join("extra");
        fs::write(&content, b"abc").unwrap();
        fs::create_dir(root.0.join("payload")).unwrap();
        let link = root.0.join("payload/item.txt");
        std::os::unix::fs::symlink(&content, &link).unwrap();
        let json = serde_json::json!({
            "schemaVersion": 2,
            "directories": ["payload"],
            "files": [{"path": "payload/item.txt", "size": 3, "sha256": format!("{:x}", Sha256::digest(b"abc"))}],
        })
        .to_string();
        let receipt = parse_schema(json.as_bytes(), 2).unwrap();
        assert!(matches!(
            verify_tree(&root.0, &receipt),
            Err(CheckError::InvalidLayout)
        ));
        assert_eq!(fs::read(&content).unwrap(), b"abc");
        fs::remove_file(&link).unwrap();
    }

    #[test]
    fn known_windows_paths_are_bounded_and_unambiguous() {
        for value in [
            "",
            "../file",
            "/root",
            "a//b",
            "foo/.",
            "a/CON.txt",
            "x:other",
            "dir\\entry",
            "a/b. ",
        ] {
            assert!(path_key(value).is_none(), "{value}");
        }
        assert_eq!(path_key("Files/Example.txt").unwrap(), "files/example.txt");
    }
}
