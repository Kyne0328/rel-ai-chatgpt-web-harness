//! Native Windows desktop owner. No IPC/renderer command, logging, generic
//! decrypt API, shell, caller-selected file, or legacy fallback.
use crate::desktop_tunnel_key::{MAX_SEAL, binding, dpapi, open, protect, slot};
use base64::{Engine, engine::general_purpose::STANDARD};
use relai_config_domain::PinnedWindowsDirectory as Anchor;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    sync::Mutex,
};
use windows_sys::Win32::{
    Security::Cryptography::{BCRYPT_SHA256_ALGORITHM, CryptHashCertificate2},
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_TYPE_DISK, GetFileInformationByHandle, GetFileType,
        GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
    },
};
use zeroize::Zeroizing;
const INDEX: &str = "native-windows-tunnel-vault.v3";
const LOCK: &str = "native-windows-tunnel-vault.owner";
const TAG: &str = "win-user-dpapi-v2:";
const LIMIT: usize = 768 * 1024;
const MAX_PEERS: usize = 12;
type Records = BTreeMap<String, String>;
fn denied() -> io::Error {
    io::Error::other("Native desktop tunnel credential unavailable.")
}
fn valid(s: &str) -> io::Result<()> {
    slot(s.as_bytes()).then_some(()).ok_or_else(denied)
}
fn decode(s: &str) -> io::Result<Vec<u8>> {
    if s.is_empty() || s.len() > MAX_SEAL.div_ceil(3) * 4 {
        return Err(denied());
    }
    let b = STANDARD.decode(s).map_err(|_| denied())?;
    if b.is_empty() || b.len() > MAX_SEAL || STANDARD.encode(&b) != s {
        return Err(denied());
    }
    Ok(b)
}
fn info(f: &File, dir: bool) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut i = BY_HANDLE_FILE_INFORMATION::default();
    let h = f.as_raw_handle();
    // SAFETY: f owns h; the information output has the API's exact type.
    if unsafe { GetFileType(h) } != FILE_TYPE_DISK
        || unsafe { GetFileInformationByHandle(h, &mut i) } == 0
        || i.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (i.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != dir
        || (!dir && i.nNumberOfLinks != 1)
    {
        return Err(denied());
    }
    Anchor::check_owned_file(f)?;
    Ok(i)
}
fn identity(f: &File) -> io::Result<[u8; 32]> {
    let i = info(f, true)?;
    let ino = u64::from(i.nFileIndexHigh) << 32 | u64::from(i.nFileIndexLow);
    let mut name = vec![0u16; 32768];
    // Old Electron v2 binds the canonical DOS path, libuv volume serial and inode.
    // Derive all three from the same held directory, never a supplied digest.
    let n = unsafe {
        GetFinalPathNameByHandleW(
            f.as_raw_handle(),
            name.as_mut_ptr(),
            name.len() as u32,
            VOLUME_NAME_DOS,
        )
    } as usize;
    if n == 0 || n >= name.len() || ino == 0 {
        return Err(denied());
    }
    let path = String::from_utf16(&name[..n]).map_err(|_| denied())?;
    let dos = path.strip_prefix(r"\\?\").ok_or_else(denied)?;
    let input = format!(
        "com.relai.mcp:desktop-profile:v2\0{}:{}\0{}",
        i.dwVolumeSerialNumber, ino, dos
    );
    let mut id = [0u8; 32];
    let mut length = 32;
    // SAFETY: input is bounded by the OS name limit and id is exactly 32 bytes.
    if unsafe {
        CryptHashCertificate2(
            BCRYPT_SHA256_ALGORITHM,
            0,
            std::ptr::null(),
            input.as_ptr(),
            input.len() as u32,
            id.as_mut_ptr(),
            &mut length,
        )
    } == 0
        || length != 32
    {
        return Err(denied());
    }
    Ok(id)
}
fn read_file(root: &Path, name: &str, limit: usize) -> io::Result<Option<Vec<u8>>> {
    let f = match OpenOptions::new()
        .read(true)
        .share_mode(1)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(root.join(name))
    {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(denied()),
    };
    info(&f, false)?;
    let len = f.metadata()?.len();
    if len == 0 || len > limit as u64 {
        return Err(denied());
    }
    let mut data = Vec::with_capacity(len as usize);
    f.take(limit as u64 + 1).read_to_end(&mut data)?;
    if data.len() as u64 != len {
        return Err(denied());
    }
    Ok(Some(data))
}
fn index_scope(id: &[u8; 32]) -> Vec<u8> {
    let mut s = b"com.relai.mcp:desktop-credential-index:v3\0".to_vec();
    s.extend_from_slice(id);
    s
}

/// In-process input; intentionally no Debug, Clone, Serialize or accessor.
pub struct RuntimeKey(Zeroizing<Vec<u8>>);
impl RuntimeKey {
    /// Convert an OS-owned password edit buffer without constructing a String.
    /// The GUI retains responsibility for wiping its UTF-16 input. All partially
    /// converted UTF-8 data is zeroized, even for invalid/unpaired input.
    pub fn from_windows_entry(units: &[u16]) -> Option<Self> {
        if !(12..=4096).contains(&units.len()) {
            return None;
        }
        let mut bytes = Zeroizing::new(Vec::with_capacity(units.len() * 3));
        let mut scalar = Zeroizing::new([0u8; 4]);
        for ch in char::decode_utf16(units.iter().copied()) {
            bytes.extend_from_slice(ch.ok()?.encode_utf8(&mut scalar[..]).as_bytes());
        }
        if !crate::desktop_tunnel_key::key(&bytes) {
            return None;
        }
        Some(Self(bytes))
    }

    pub fn take(bytes: Vec<u8>) -> Self {
        Self(Zeroizing::new(bytes))
    }
}
#[derive(Debug, Eq, PartialEq, Copy, Clone)]
pub enum Migration {
    Imported,
    AlreadyConfigured,
    Missing,
    ReentryRequired,
}
pub struct Vault {
    profile: PathBuf,
    id: [u8; 32],
    _lease: File,
    gate: Mutex<()>,
}
impl Vault {
    pub fn start(profile: &Path) -> io::Result<Self> {
        Anchor::with_owned_profile(profile, |root, f| {
            let id = identity(f)?;
            // FILE_SHARE_NONE gives one profile owner across threads/processes; OS
            // releases this lease on exit. The fixed empty file stores no credential.
            let lease = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .share_mode(0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(root.join(LOCK))?;
            info(&lease, false)?;
            if lease.metadata()?.len() != 0 {
                return Err(denied());
            }
            Ok(Self {
                profile: profile.to_owned(),
                id,
                _lease: lease,
                gate: Mutex::new(()),
            })
        })
        .map_err(|_| denied())
    }
    fn with<T>(&self, op: impl FnOnce(&Path, &mut Records) -> io::Result<T>) -> io::Result<T> {
        let _guard = self.gate.lock().map_err(|_| denied())?;
        Anchor::with_owned_profile(&self.profile, |root, f| {
            if identity(f)? != self.id {
                return Err(denied());
            }
            let mut records = match read_file(root, INDEX, LIMIT)? {
                None => Records::new(),
                Some(cipher) => {
                    let inner = dpapi(false, &index_scope(&self.id), &cipher, LIMIT)
                        .map_err(|_| denied())?;
                    serde_json::from_slice(&inner).map_err(|_| denied())?
                }
            };
            if records.keys().filter(|s| !s.is_empty()).count() > MAX_PEERS
                || records
                    .iter()
                    .any(|(s, v)| valid(s).is_err() || decode(v).is_err())
            {
                return Err(denied());
            }
            op(root, &mut records)
        })
        .map_err(|_| denied())
    }
    fn persist(&self, root: &Path, r: &Records) -> io::Result<()> {
        // Outer index is authenticated; its payload contains names and *separately*
        // slot-bound ciphertext only. A mutation never decrypts any other slot.
        let encoded = serde_json::to_vec(r).map_err(|_| denied())?;
        let protected =
            dpapi(true, &index_scope(&self.id), &encoded, LIMIT).map_err(|_| denied())?;
        let mut temp = tempfile::NamedTempFile::new_in(root)?;
        info(temp.as_file(), false)?;
        temp.write_all(&protected)?;
        temp.as_file().sync_all()?;
        temp.persist(root.join(INDEX)).map_err(|_| denied())?;
        Ok(())
    }
    fn load(&self, s: &str, cipher: &str) -> io::Result<Zeroizing<Vec<u8>>> {
        open(&binding(&self.id, s.as_bytes()), &decode(cipher)?).map_err(|_| denied())
    }
    fn write(&self, root: &Path, r: &mut Records, s: &str, key: &[u8]) -> io::Result<()> {
        if !s.is_empty()
            && !r.contains_key(s)
            && r.keys().filter(|k| !k.is_empty()).count() >= MAX_PEERS
        {
            return Err(denied());
        }
        let scope = binding(&self.id, s.as_bytes());
        let cipher = protect(&scope, key).map_err(|_| denied())?;
        if open(&scope, &cipher).map_err(|_| denied())?.as_slice() != key {
            return Err(denied());
        }
        r.insert(s.to_owned(), STANDARD.encode(&cipher));
        self.persist(root, r)
    }
    /// Empty slot is primary. Additional IDs are deliberately case-sensitive.
    pub fn status(&self, s: &str) -> io::Result<bool> {
        valid(s)?;
        self.with(|_, r| match r.get(s) {
            None => Ok(false),
            Some(c) => {
                self.load(s, c)?;
                Ok(true)
            }
        })
    }
    pub fn store(&self, s: &str, key: RuntimeKey) -> io::Result<()> {
        valid(s)?;
        self.with(|root, r| self.write(root, r, s, &key.0))
    }
    /// Only the trusted runtime receives a temporary borrow, after custody checks.
    pub fn with_runtime_key(
        &self,
        s: &str,
        consume: impl FnOnce(&[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        valid(s)?;
        let key = self.with(|_, r| self.load(s, r.get(s).ok_or_else(denied)?))?;
        consume(&key).map_err(|_| denied())
    }
    pub fn delete(&self, s: &str) -> io::Result<bool> {
        valid(s)?;
        self.with(|root, r| {
            if r.remove(s).is_none() {
                return Ok(false);
            }
            self.persist(root, r)?;
            Ok(true)
        })
    }
    pub fn rebind(&self, from: &str, to: &str) -> io::Result<()> {
        valid(from)?;
        valid(to)?;
        if from.is_empty() || from == to {
            return Err(denied());
        }
        self.with(|root, r| {
            if r.contains_key(to) {
                return Err(denied());
            }
            let key = self.load(from, r.get(from).ok_or_else(denied)?)?;
            r.remove(from);
            self.write(root, r, to, &key)
        })
    }
    /// Import one exact pre-existing native record. Never rewrite original files
    /// or overwrite a configured destination. Chromium records need re-entry; do
    /// not recover browser master keys, guess another provider or weaken storage.
    pub fn migrate(&self, s: &str) -> io::Result<Migration> {
        valid(s)?;
        self.with(|root, r| {
            if let Some(c) = r.get(s) {
                self.load(s, c)?;
                return Ok(Migration::AlreadyConfigured);
            }
            let Some(record) = old_record(root, s)? else {
                return Ok(Migration::Missing);
            };
            if let Some(c) = record.strip_prefix(TAG) {
                let key = self.load(s, c)?;
                self.write(root, r, s, &key)?;
                return Ok(Migration::Imported);
            }
            let b = decode(&record)?;
            if b.starts_with(b"v10") || b.starts_with(b"v11") {
                Ok(Migration::ReentryRequired)
            } else {
                Err(denied())
            }
        })
    }
}
#[derive(Deserialize)]
struct Primary {
    version: u8,
    #[serde(rename = "encryptedApiKey")]
    ciphertext: String,
}
#[derive(Deserialize)]
struct Peers {
    version: u8,
    connections: Vec<Peer>,
}
#[derive(Deserialize)]
struct Peer {
    #[serde(rename = "tunnelId")]
    id: String,
    #[serde(rename = "encryptedApiKey")]
    ciphertext: String,
}
fn old_record(root: &Path, s: &str) -> io::Result<Option<String>> {
    if s.is_empty() {
        let Some(b) = read_file(root, "openai-tunnel-credentials.json", 64 * 1024)? else {
            return Ok(None);
        };
        let p: Primary = serde_json::from_slice(&b).map_err(|_| denied())?;
        return if p.version == 1 {
            Ok(Some(p.ciphertext))
        } else {
            Err(denied())
        };
    }
    let Some(b) = read_file(root, "openai-additional-tunnels.json", LIMIT)? else {
        return Ok(None);
    };
    let p: Peers = serde_json::from_slice(&b).map_err(|_| denied())?;
    if p.version != 1 || p.connections.len() > MAX_PEERS {
        return Err(denied());
    }
    let mut names = BTreeSet::new();
    let mut selected = None;
    for peer in p.connections {
        valid(&peer.id)?;
        if peer.id.is_empty() || !names.insert(peer.id.clone()) {
            return Err(denied());
        }
        if peer.id == s {
            selected = Some(peer.ciphertext)
        }
    }
    Ok(selected)
}
