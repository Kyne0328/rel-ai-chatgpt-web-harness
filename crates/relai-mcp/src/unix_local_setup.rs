//! The native Unix owner's private first-run config/bearer transaction. The desktop owner
//! still starts the existing authenticated HTTP service and publishes the
//! connector profile only after readiness; this module never starts it.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags, Stat};
use rustix::io::Errno;
use rustix::process::geteuid;
use serde_json::json;
#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd;
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Write},
    os::fd::OwnedFd,
    path::{Component, Path, PathBuf},
    sync::Arc,
};
use zeroize::Zeroizing;

const FILE_MODE: Mode = Mode::from_raw_mode(0o600);
const DIRECTORY_MODE: Mode = Mode::from_raw_mode(0o700);
#[cfg(target_os = "linux")]
const TRAVERSE: OFlags = OFlags::PATH
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
#[cfg(target_os = "macos")]
// Search-only avoids assuming every legitimate ancestor can be listed.
const TRAVERSE: OFlags = OFlags::from_bits_retain(libc::O_SEARCH as _)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const PRIVATE: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileId {
    device: u64,
    inode: u64,
}

impl FileId {
    fn from_stat(stat: &Stat) -> Self {
        Self {
            device: stat.st_dev as u64,
            inode: stat.st_ino as u64,
        }
    }
}

#[derive(Clone)]
enum HeldFile {
    Claim(Arc<File>),
    Publication(Arc<File>),
}

#[derive(Clone)]
struct Entry {
    parent: Arc<OwnedFd>,
    leaf: OsString,
    identity: FileId,
    directory: bool,
    // Pin claims and published files through rollback. A removed inode
    // must not be recycled into an unrelated pathname replacement.
    held_file: Option<HeldFile>,
}

impl Entry {
    fn new(parent: Arc<OwnedFd>, leaf: &OsStr, stat: &Stat, directory: bool) -> Self {
        Self {
            parent,
            leaf: leaf.to_owned(),
            identity: FileId::from_stat(stat),
            directory,
            held_file: None,
        }
    }

    fn observed(&self) -> io::Result<Stat> {
        let stat = fs::statat(&*self.parent, &self.leaf, AtFlags::SYMLINK_NOFOLLOW)?;
        let expected = if self.directory {
            FileType::Directory
        } else {
            FileType::RegularFile
        };
        if FileId::from_stat(&stat) != self.identity
            || stat.st_uid != geteuid().as_raw()
            || FileType::from_raw_mode(stat.st_mode) != expected
            || self.held_file.as_ref().is_some_and(|held| {
                let file = match held {
                    HeldFile::Claim(_) if stat.st_nlink != 1 => return true,
                    HeldFile::Claim(file) | HeldFile::Publication(file) => file,
                };
                !fs::fstat(&**file).is_ok_and(|held| FileId::from_stat(&held) == self.identity)
            })
        {
            return Err(io::Error::other("native local setup state changed"));
        }
        Ok(stat)
    }

    fn remove_owned(&self) -> io::Result<()> {
        self.observed()?;
        fs::unlinkat(
            &*self.parent,
            &self.leaf,
            if self.directory {
                AtFlags::REMOVEDIR
            } else {
                AtFlags::empty()
            },
        )?;
        Ok(())
    }
}

#[derive(Default)]
struct Transaction {
    entries: Vec<Entry>,
}

impl Drop for Transaction {
    fn drop(&mut self) {
        // Keep any pre-existing or replaced inode. Only work still in this
        // transaction can be rolled back; a successful handoff clears it.
        for entry in self.entries.iter().rev() {
            let _ = entry.remove_owned();
        }
    }
}

struct Directory {
    path: PathBuf,
    fd: Arc<OwnedFd>,
}

impl Directory {
    fn verify(&self) -> io::Result<()> {
        let named = open_directory(&self.path, None)?;
        if FileId::from_stat(&fs::fstat(&*named.fd)?) != FileId::from_stat(&fs::fstat(&*self.fd)?) {
            return Err(io::Error::other("native local setup directory changed"));
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
fn canonical_system_alias(path: &Path) -> io::Result<std::borrow::Cow<'_, Path>> {
    // Darwin supplies these root aliases. Walk the fixed target component
    // by component like every other path; never canonicalize a user redirect.
    for (alias, target) in [("/var", "private/var"), ("/tmp", "private/tmp")] {
        if let Ok(suffix) = path.strip_prefix(alias) {
            let target = Path::new(target);
            let full = Path::new("/").join(target);
            let link = std::fs::read_link(alias)?;
            if link != target && link != full {
                return Err(io::Error::other("native local setup system alias changed"));
            }
            return Ok(std::borrow::Cow::Owned(full.join(suffix)));
        }
    }
    Ok(std::borrow::Cow::Borrowed(path))
}

#[cfg(target_os = "linux")]
fn restrict_created_directory(fd: &OwnedFd) -> io::Result<()> {
    // The O_PATH fd pins the object even when the umask removed owner bits.
    fs::chmod(format!("/proc/self/fd/{}", fd.as_raw_fd()), DIRECTORY_MODE)?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn restrict_created_directory(fd: &OwnedFd) -> io::Result<()> {
    fs::fchmod(fd, DIRECTORY_MODE)?;
    Ok(())
}

fn open_created_directory(parent: &OwnedFd, leaf: &OsStr) -> io::Result<OwnedFd> {
    match fs::openat(parent, leaf, TRAVERSE, Mode::empty()) {
        #[cfg(target_os = "macos")]
        // A restrictive umask can remove search without removing read. Still
        // pin the directory before changing its mode; never change the process
        // umask or chmod by pathname. If neither opens, the transaction fails.
        Err(Errno::ACCESS) => Ok(fs::openat(parent, leaf, PRIVATE, Mode::empty())?),
        result => Ok(result?),
    }
}

fn open_directory(path: &Path, mut transaction: Option<&mut Transaction>) -> io::Result<Directory> {
    if !path.is_absolute() {
        return Err(io::Error::other(
            "native local setup requires absolute paths",
        ));
    }
    #[cfg(target_os = "macos")]
    let walk = canonical_system_alias(path)?;
    #[cfg(not(target_os = "macos"))]
    let walk = path;
    let mut current = Arc::new(fs::open("/", TRAVERSE, Mode::empty())?);
    for component in walk.components() {
        let leaf = match component {
            Component::RootDir => continue,
            Component::Normal(leaf) => leaf,
            _ => {
                return Err(io::Error::other(
                    "native local setup path is not normalized",
                ));
            }
        };
        let next = match fs::openat(&*current, leaf, TRAVERSE, Mode::empty()) {
            Ok(existing) => existing,
            Err(Errno::NOENT) => {
                let txn = transaction
                    .as_deref_mut()
                    .ok_or_else(|| io::Error::from(Errno::NOENT))?;
                // A concurrent mkdir is not our directory. Refuse it rather
                // than changing its mode or taking ownership of its cleanup.
                fs::mkdirat(&*current, leaf, DIRECTORY_MODE)?;
                let stat = fs::statat(&*current, leaf, AtFlags::SYMLINK_NOFOLLOW)?;
                if stat.st_uid != geteuid().as_raw()
                    || FileType::from_raw_mode(stat.st_mode) != FileType::Directory
                {
                    return Err(io::Error::other(
                        "native local setup directory owner changed",
                    ));
                }
                txn.entries
                    .push(Entry::new(current.clone(), leaf, &stat, true));
                let created = open_created_directory(&current, leaf)?;
                if FileId::from_stat(&fs::fstat(&created)?) != FileId::from_stat(&stat) {
                    return Err(io::Error::other("native local setup directory changed"));
                }
                if stat.st_mode & 0o7777 != 0o700 {
                    restrict_created_directory(&created)?;
                }
                created
            }
            Err(error) => return Err(error.into()),
        };
        current = Arc::new(next);
    }
    let fd = fs::openat(&*current, ".", PRIVATE, Mode::empty())?;
    let stat = fs::fstat(&fd)?;
    if stat.st_uid != geteuid().as_raw() || stat.st_mode & 0o077 != 0 {
        return Err(io::Error::other(
            "native local setup directory is not private",
        ));
    }
    Ok(Directory {
        path: path.to_path_buf(),
        fd: Arc::new(fd),
    })
}

fn claim_plain_setup(
    txn: &mut Transaction,
    state: &Directory,
    config: &Directory,
) -> io::Result<Vec<Entry>> {
    let name = OsStr::new(".relai-local-setup-claim-v1");
    let mut claims = Vec::with_capacity(2);
    let mut ordered = [
        (FileId::from_stat(&fs::fstat(&*state.fd)?), state),
        (FileId::from_stat(&fs::fstat(&*config.fd)?), config),
    ];
    ordered.sort_unstable_by_key(|(id, _)| (id.device, id.inode));
    let mut prior = None;
    for (identity, directory) in ordered {
        if prior == Some(identity) {
            continue;
        }
        prior = Some(identity);
        let marker = fs::openat(
            &*directory.fd,
            name,
            OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            FILE_MODE,
        )?;
        let mut entry = Entry::new(directory.fd.clone(), name, &fs::fstat(&marker)?, false);
        entry.held_file = Some(HeldFile::Claim(Arc::new(File::from(marker))));
        txn.entries.push(entry.clone());
        claims.push(entry);
    }
    verify_plain_claims(&claims)?;
    Ok(claims)
}

fn verify_plain_claims(claims: &[Entry]) -> io::Result<()> {
    for claim in claims {
        if claim.observed()?.st_nlink != 1 {
            return Err(io::Error::other("native local setup claim changed"));
        }
    }
    Ok(())
}

fn require_absent(directory: &Directory, leaf: &OsStr) -> io::Result<()> {
    match fs::statat(&*directory.fd, leaf, AtFlags::SYMLINK_NOFOLLOW) {
        Err(Errno::NOENT) => Ok(()),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "native local setup has saved state",
        )),
        Err(error) => Err(error.into()),
    }
}

fn os_random<const N: usize>() -> io::Result<Zeroizing<[u8; N]>> {
    let mut bytes = Zeroizing::new([0_u8; N]);
    getrandom::fill(&mut *bytes)
        .map_err(|_| io::Error::other("native local setup randomness unavailable"))?;
    Ok(bytes)
}

fn publish(
    txn: &mut Transaction,
    directory: &Directory,
    leaf: &OsStr,
    contents: &[u8],
    mode: SetupMode,
    before_link: impl FnOnce() -> io::Result<()>,
) -> io::Result<Entry> {
    let nonce = os_random::<16>()?;
    let name = OsString::from(format!(
        ".relai-native-setup-{}-{}.tmp",
        std::process::id(),
        URL_SAFE_NO_PAD.encode(&*nonce)
    ));
    let opened = fs::openat(
        &*directory.fd,
        &name,
        OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        FILE_MODE,
    )?;
    let stat = fs::fstat(&opened)?;
    let file = Arc::new(File::from(opened));
    let mut staged = Entry::new(directory.fd.clone(), &name, &stat, false);
    let mut published = Entry::new(directory.fd.clone(), leaf, &stat, false);
    if mode.debian() {
        let pin = HeldFile::Publication(file.clone());
        staged.held_file = Some(pin.clone());
        published.held_file = Some(pin);
    }
    let staged_index = txn.entries.len();
    txn.entries.push(staged.clone());
    // Never rely on umask for the exact private file mode.
    fs::fchmod(&*file, FILE_MODE)?;
    (&*file).write_all(contents)?;
    file.sync_all()?;
    before_link()?;
    let observed = staged.observed()?;
    if mode.debian() && observed.st_nlink != 1 {
        return Err(io::Error::other("native local setup stage changed"));
    }
    link_staged(directory, &staged, &published)?;
    finish_publication(txn, directory, &staged, published, staged_index)
}

fn finish_publication(
    txn: &mut Transaction,
    directory: &Directory,
    staged: &Entry,
    published: Entry,
    staged_index: usize,
) -> io::Result<Entry> {
    // Record the exact published inode before looking up the staged name
    // again. Even if staging was renamed, rollback owns its published link.
    txn.entries.push(published.clone());
    staged.remove_owned()?;
    txn.entries.remove(staged_index);
    fs::fsync(&*directory.fd)?;
    Ok(published)
}

fn link_staged(directory: &Directory, staged: &Entry, published: &Entry) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    if let Some(HeldFile::Publication(file)) = &staged.held_file {
        // Link the held inode, not the temporary name. A replacement at the
        // temporary name must never be published as the config or credential.
        fs::linkat(
            fs::CWD,
            format!("/proc/self/fd/{}", file.as_raw_fd()),
            &*directory.fd,
            &published.leaf,
            AtFlags::SYMLINK_FOLLOW,
        )?;
        return Ok(());
    }
    fs::linkat(
        &*directory.fd,
        &staged.leaf,
        &*directory.fd,
        &published.leaf,
        AtFlags::empty(),
    )?;
    Ok(())
}

pub struct SetupReceipt {
    config_dir: Directory,
    config: Entry,
    state_dir: Directory,
    credentials: Entry,
}

impl SetupReceipt {
    pub fn verify(&self) -> io::Result<()> {
        self.config_dir.verify()?;
        self.state_dir.verify()?;
        for entry in [&self.config, &self.credentials] {
            let stat = entry.observed()?;
            if stat.st_mode & 0o7777 != 0o600 || stat.st_nlink != 1 {
                return Err(io::Error::other("native local setup file is not private"));
            }
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    pub fn cli_receipt(&self) -> io::Result<serde_json::Value> {
        self.verify()?;
        let entry = |file: &Entry| -> io::Result<serde_json::Value> {
            let id = FileId::from_stat(&file.observed()?);
            Ok(json!({"device": id.device.to_string(), "inode": id.inode.to_string()}))
        };
        Ok(json!({"ok":true,"files":{
            "config": entry(&self.config)?, "credentials": entry(&self.credentials)?
        }}))
    }
}

pub fn initialize(config_path: &Path, state: &Path) -> io::Result<SetupReceipt> {
    initialize_pair(config_path, state, SetupMode::Plain)
}

#[cfg(target_os = "linux")]
pub fn initialize_cli(config_path: &Path, state: &Path) -> io::Result<SetupReceipt> {
    initialize_pair(config_path, state, SetupMode::Cli)
}

/// The checked ordinary Debian desktop caller supplies its default config/state
/// pair; this still creates only a plain profile, never a Work writer slot.
#[cfg(target_os = "linux")]
pub fn initialize_debian(config_path: &Path, state: &Path) -> io::Result<SetupReceipt> {
    if config_path.parent() != Some(state)
        || config_path.file_name() != Some(OsStr::new("config.json"))
    {
        return Err(io::Error::other(
            "native local setup requires the usual config/state pair",
        ));
    }
    initialize_pair(config_path, state, SetupMode::Debian)
}

#[derive(Clone, Copy)]
enum SetupMode {
    Plain,
    #[cfg(target_os = "linux")]
    Cli,
    #[cfg(target_os = "linux")]
    Debian,
}

impl SetupMode {
    fn debian(self) -> bool {
        match self {
            #[cfg(target_os = "linux")]
            Self::Debian => true,
            _ => false,
        }
    }

    fn cli(self) -> bool {
        match self {
            #[cfg(target_os = "linux")]
            Self::Cli => true,
            _ => false,
        }
    }
}

// First-run Debian setup may create a plain profile, but it must not
// adopt an orphaned database or compete with another setup owner. Only
// inspect the reserved names; opening a SQLite lock inode can drop locks.
#[cfg(target_os = "linux")]
fn verify_debian_setup(
    state: &Directory,
    config: &Directory,
    claims: &[Entry],
    published: Option<(&Entry, &[u8])>,
) -> io::Result<()> {
    use relai_config_domain::storage::{Slot, c_name, read_slot};
    use std::os::unix::fs::MetadataExt;
    if claims.len() != 1 {
        return Err(io::Error::other("native local setup claim changed"));
    }
    state.verify()?;
    config.verify()?;
    verify_plain_claims(claims)?;
    if let Some((entry, expected)) = published {
        let stat = entry.observed()?;
        if stat.st_mode & 0o7777 != 0o600 || stat.st_size as usize != expected.len() {
            return Err(io::Error::other("native local setup config changed"));
        }
        // Reuse the bounded, nonblocking, no-follow config reader. A
        // same-inode edit between config and .env must also be refused.
        let directory = File::from(config.fd.try_clone()?);
        let Slot::Valid(snapshot, _) = read_slot(&directory, &c_name(&entry.leaf)?)? else {
            return Err(io::Error::other("native local setup config changed"));
        };
        if snapshot.metadata().dev() != entry.identity.device
            || snapshot.metadata().ino() != entry.identity.inode
            || snapshot.bytes() != expected
        {
            return Err(io::Error::other("native local setup config changed"));
        }
    }
    for name in [
        "work-writer-lifetime-v1.sqlite",
        "work-writer-lifetime-v1.sqlite-wal",
        "work-writer-lifetime-v1.sqlite-shm",
        "work-writer-lifetime-v1.sqlite-journal",
        "durable-state.sqlite",
        "durable-state.sqlite-wal",
        "durable-state.sqlite-shm",
        "durable-state.sqlite-journal",
        "durable-state.sqlite.bak",
        "durable-state.sqlite.validated.json",
    ] {
        require_absent(state, OsStr::new(name))?;
    }
    verify_plain_claims(claims)
}

fn initialize_pair(config_path: &Path, state: &Path, mode: SetupMode) -> io::Result<SetupReceipt> {
    let state_text = state
        .to_str()
        .filter(|_| state.is_absolute())
        .ok_or_else(|| {
            io::Error::other("native local setup requires an absolute Unicode state path")
        })?;
    let config_parent = config_path
        .parent()
        .filter(|_| config_path.is_absolute())
        .ok_or_else(|| io::Error::other("native local setup requires an absolute config path"))?;
    if config_path.to_str().is_none() {
        return Err(io::Error::other(
            "native local setup requires a Unicode config path",
        ));
    }
    let config_leaf = config_path
        .file_name()
        .ok_or_else(|| io::Error::other("native local setup requires a config file"))?;
    let mut backup = config_leaf.to_owned();
    backup.push(".bak");

    let mut default =
        relai_config_domain::config::normalize(&json!({"stateDir": state_text}), state, state)
            .map_err(|_| io::Error::other("native local setup defaults are invalid"))?;
    // Match the existing pristine file: the reader derives the audit path
    // from the current state directory when this field is blank.
    default["auditLogPath"] = json!("");
    let mut config_bytes = serde_json::to_vec_pretty(&default)?;
    config_bytes.push(b'\n');

    let mut txn = Transaction::default();
    let state_dir = open_directory(state, Some(&mut txn))?;
    let config_dir = open_directory(config_parent, Some(&mut txn))?;
    // The Debian desktop uses the same one-shot claim as the Linux CLI
    // and Node enrollment. Other callers keep their existing mode.
    let claims = if mode.cli() || mode.debian() {
        claim_plain_setup(&mut txn, &state_dir, &config_dir)?
    } else {
        Vec::new()
    };
    for name in [config_leaf, backup.as_os_str()] {
        require_absent(&config_dir, name)?;
    }
    for name in [".env", ".env.bak", "connection.json", "connection.json.bak"] {
        require_absent(&state_dir, OsStr::new(name))?;
    }
    // A partial explicit enrollment is not an ordinary fresh profile. Check
    // the reserved name through the held directory; do not open the writer DB.
    if mode.cli() {
        require_absent(&state_dir, OsStr::new("work-writer-lifetime-v1.sqlite"))?;
    }
    let verify_setup = |_config: Option<&Entry>| {
        #[cfg(target_os = "linux")]
        if mode.debian() {
            return verify_debian_setup(
                &state_dir,
                &config_dir,
                &claims,
                _config.map(|entry| (entry, config_bytes.as_slice())),
            );
        }
        verify_plain_claims(&claims)
    };
    verify_setup(None)?;

    let random = os_random::<32>()?;
    let token = Zeroizing::new(URL_SAFE_NO_PAD.encode(&*random));
    let credentials = Zeroizing::new(format!(
        "# Rel.AI MCP local launch secrets.\n# Keep this file private. It is generated by the Rel.AI MCP desktop app.\nREL_AI_MCP_PORT=3333\nREL_AI_MCP_TOKEN=\"{}\"\nREL_AI_MCP_LOCAL_ONLY=1\n",
        &*token,
    ));
    let config = publish(
        &mut txn,
        &config_dir,
        config_leaf,
        &config_bytes,
        mode,
        || verify_setup(None),
    )?;
    // Credentials remain last. Recheck the named config and the held
    // claim after staging and syncing the secret, just before its link.
    let credentials = publish(
        &mut txn,
        &state_dir,
        OsStr::new(".env"),
        credentials.as_bytes(),
        mode,
        || verify_setup(Some(&config)),
    )?;
    #[cfg(target_os = "linux")]
    if mode.debian() {
        verify_setup(Some(&config))?;
    }
    let receipt = SetupReceipt {
        config_dir,
        config,
        state_dir,
        credentials,
    };
    receipt.verify()?;
    if mode.cli() {
        require_absent(
            &receipt.state_dir,
            OsStr::new("work-writer-lifetime-v1.sqlite"),
        )?;
    }
    verify_plain_claims(&claims)?;
    for claim in claims.iter().rev() {
        claim.remove_owned()?;
    }
    // Beyond the handoff the runtime never deletes the config or credential.
    txn.entries.clear();
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs as std_fs;
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

    fn private_directory(path: &Path) {
        std_fs::create_dir(path).unwrap();
        std_fs::set_permissions(path, std_fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_system_tmp_alias_uses_the_same_private_receipt_but_rejects_user_links() {
        let work = tempfile::tempdir_in("/tmp").unwrap();
        let canonical = work.path().canonicalize().unwrap();
        assert_ne!(work.path(), canonical);
        let state = work.path().join("state");
        let config = state.join("config.json");
        let receipt = initialize(&config, &state).unwrap();
        receipt.verify().unwrap();
        assert!(canonical.join("state/.env").is_file());
        let saved: serde_json::Value =
            serde_json::from_slice(&std_fs::read(config).unwrap()).unwrap();
        assert_eq!(saved["stateDir"], json!(state));
        let redirect = work.path().join("redirect");
        let untouched = canonical.join("untouched");
        private_directory(&untouched);
        symlink(&untouched, &redirect).unwrap();
        assert!(initialize(&redirect.join("config.json"), &redirect).is_err());
        assert_eq!(std_fs::read_dir(untouched).unwrap().count(), 0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_private_state_under_a_search_only_ancestor_is_admitted() {
        let work = tempfile::tempdir().unwrap();
        let ancestor = work.path().join("ancestor");
        let state = ancestor.join("state");
        private_directory(&ancestor);
        private_directory(&state);
        std_fs::set_permissions(&ancestor, std_fs::Permissions::from_mode(0o111)).unwrap();
        assert!(std_fs::read_dir(&ancestor).is_err());
        let result = initialize(&state.join("config.json"), &state);
        std_fs::set_permissions(&ancestor, std_fs::Permissions::from_mode(0o700)).unwrap();
        result.unwrap().verify().unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn plain_cli_keeps_receipt_shape_and_never_publishes_over_an_enrolled_slot() {
        let work = tempfile::tempdir().unwrap();
        let state = work.path().join("state");
        let config = state.join("config.json");
        let receipt = initialize_cli(&config, &state).unwrap();
        let metadata = |path: &Path| {
            let stat = std_fs::metadata(path).unwrap();
            assert_eq!(stat.mode() & 0o777, 0o600);
            json!({"device":stat.dev().to_string(),"inode":stat.ino().to_string()})
        };
        assert_eq!(
            receipt.cli_receipt().unwrap(),
            json!({"ok":true,"files":{
                "config":metadata(&config),"credentials":metadata(&state.join(".env"))
            }})
        );
        assert!(initialize_cli(&config, &state).is_err());

        let guarded = work.path().join("guarded");
        private_directory(&guarded);
        let slot = guarded.join("work-writer-lifetime-v1.sqlite");
        std_fs::write(&slot, b"inert reserved name").unwrap();
        assert!(initialize_cli(&guarded.join("config.json"), &guarded).is_err());
        assert_eq!(std_fs::read(&slot).unwrap(), b"inert reserved name");
        assert_eq!(std_fs::read_dir(guarded).unwrap().count(), 1);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn debian_desktop_refuses_other_owner_and_orphaned_work_without_adopting_state() {
        let work = tempfile::tempdir().unwrap();
        let state = work.path().join("state");
        private_directory(&state);
        let config = state.join("config.json");
        let marker = state.join(".relai-local-setup-claim-v1");
        {
            let dir = open_directory(&state, None).unwrap();
            let mut txn = Transaction::default();
            let claims = claim_plain_setup(&mut txn, &dir, &dir).unwrap();
            assert!(initialize_debian(&config, &state).is_err());
            assert!(initialize_cli(&config, &state).is_err());
            verify_plain_claims(&claims).unwrap();
            assert!(!config.exists() && !state.join(".env").exists());
        }
        assert!(!marker.exists());
        for leaf in [
            "work-writer-lifetime-v1.sqlite",
            "work-writer-lifetime-v1.sqlite-wal",
            "work-writer-lifetime-v1.sqlite-shm",
            "work-writer-lifetime-v1.sqlite-journal",
            "durable-state.sqlite",
            "durable-state.sqlite-wal",
            "durable-state.sqlite-shm",
            "durable-state.sqlite-journal",
            "durable-state.sqlite.bak",
            "durable-state.sqlite.validated.json",
        ] {
            let saved = state.join(leaf);
            std_fs::write(&saved, b"saved").unwrap();
            let inode = saved.metadata().unwrap().ino();
            assert!(initialize_debian(&config, &state).is_err(), "{leaf}");
            assert_eq!(saved.metadata().unwrap().ino(), inode);
            assert_eq!(std_fs::read(&saved).unwrap(), b"saved");
            assert_eq!(std_fs::read_dir(&state).unwrap().count(), 1);
            std_fs::remove_file(saved).unwrap();
        }
        let receipt = initialize_debian(&config, &state).unwrap();
        receipt.verify().unwrap();
        let bytes = std_fs::read(&config).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert!(value.get("requiredWorkWriterEpoch").is_none());
        assert_eq!(std_fs::read_dir(&state).unwrap().count(), 2);
        // A normal saved profile can acquire state *after* first run.
        std_fs::write(state.join("durable-state.sqlite"), b"existing").unwrap();
        receipt.verify().unwrap();
        assert!(initialize_debian(&config, &state).is_err());
        assert_eq!(std_fs::read(config).unwrap(), bytes);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn debian_precredential_recheck_prevents_publication_across_changed_state() {
        for change in ["config", "claim", "directory", "database", "edit"] {
            let work = tempfile::tempdir().unwrap();
            let state = work.path().join("state");
            private_directory(&state);
            let mut txn = Transaction::default();
            let dir = open_directory(&state, None).unwrap();
            let claims = claim_plain_setup(&mut txn, &dir, &dir).unwrap();
            let name = OsStr::new("config.json");
            let bytes = br#"{"version":7}"#;
            let config = publish(&mut txn, &dir, name, bytes, SetupMode::Debian, || {
                verify_debian_setup(&dir, &dir, &claims, None)
            })
            .unwrap();
            let check = || verify_debian_setup(&dir, &dir, &claims, Some((&config, bytes)));
            check().unwrap();
            let moved = work.path().join("moved");
            let foreign = match change {
                "config" => {
                    let path = state.join(name);
                    std_fs::rename(&path, &moved).unwrap();
                    std_fs::write(&path, bytes).unwrap();
                    Some(path)
                }
                "claim" => {
                    let path = state.join(".relai-local-setup-claim-v1");
                    std_fs::rename(&path, &moved).unwrap();
                    std_fs::write(&path, b"foreign").unwrap();
                    Some(path)
                }
                "directory" => {
                    std_fs::rename(&state, &moved).unwrap();
                    private_directory(&state);
                    None
                }
                "database" => {
                    let path = state.join("durable-state.sqlite");
                    std_fs::write(&path, b"foreign").unwrap();
                    Some(path)
                }
                "edit" => {
                    std_fs::write(state.join(name), br#"{"version":6}"#).unwrap();
                    None
                }
                _ => unreachable!(),
            };
            assert!(
                publish(
                    &mut txn,
                    &dir,
                    OsStr::new(".env"),
                    b"inert",
                    SetupMode::Debian,
                    check
                )
                .is_err()
            );
            assert!(!state.join(".env").exists() && !moved.join(".env").exists());
            drop(txn);
            if let Some(path) = foreign {
                assert!(path.is_file());
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn debian_stage_replacement_cannot_publish_unrelated_bytes_or_leak_the_final_link() {
        for replace_before_link in [true, false] {
            let work = tempfile::tempdir().unwrap();
            let state = work.path().join("state");
            private_directory(&state);
            let directory = open_directory(&state, None).unwrap();
            let temporary = OsStr::new("staged.tmp");
            let final_name = OsStr::new(".env");
            let file = fs::openat(
                &*directory.fd,
                temporary,
                OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                FILE_MODE,
            )
            .unwrap();
            let stat = fs::fstat(&file).unwrap();
            let mut staged = Entry::new(directory.fd.clone(), temporary, &stat, false);
            let mut published = Entry::new(directory.fd.clone(), final_name, &stat, false);
            let mut file = File::from(file);
            file.write_all(b"owned placeholder").unwrap();
            file.sync_all().unwrap();
            let pinned = HeldFile::Publication(Arc::new(file));
            staged.held_file = Some(pinned.clone());
            published.held_file = Some(pinned);
            let mut txn = Transaction {
                entries: vec![staged.clone()],
            };
            assert_eq!(staged.observed().unwrap().st_nlink, 1);
            let old = state.join(temporary);
            let moved = state.join("moved-stage");
            let switch_stage = || {
                std_fs::rename(&old, &moved).unwrap();
                std_fs::write(&old, b"unrelated replacement").unwrap();
            };
            if replace_before_link {
                switch_stage();
            }
            link_staged(&directory, &staged, &published).unwrap();
            let final_path = state.join(final_name);
            assert_eq!(std_fs::read(&final_path).unwrap(), b"owned placeholder");
            if !replace_before_link {
                switch_stage();
            }
            assert!(finish_publication(&mut txn, &directory, &staged, published, 0).is_err());
            drop(txn);
            assert!(!final_path.exists());
            assert_eq!(std_fs::read(old).unwrap(), b"unrelated replacement");
            assert_eq!(std_fs::read(moved).unwrap(), b"owned placeholder");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn claim_dedupes_same_dir_and_releases_only_owned_part_of_a_cross_directory_conflict() {
        let work = tempfile::tempdir().unwrap();
        let name = ".relai-local-setup-claim-v1";
        let first = work.path().join("first");
        let second = work.path().join("second");
        private_directory(&first);
        private_directory(&second);
        let mut ordered = [first, second];
        ordered.sort_by_key(|path| std_fs::metadata(path).unwrap().ino());
        let first = open_directory(&ordered[0], None).unwrap();
        let second = open_directory(&ordered[1], None).unwrap();
        {
            let mut txn = Transaction::default();
            assert_eq!(
                claim_plain_setup(&mut txn, &first, &first).unwrap().len(),
                1
            );
        }
        assert_eq!(std_fs::read_dir(&ordered[0]).unwrap().count(), 0);
        let stale = ordered[1].join(name);
        std_fs::write(&stale, b"inert foreign claim").unwrap();
        let inode = std_fs::metadata(&stale).unwrap().ino();
        {
            let mut txn = Transaction::default();
            assert!(claim_plain_setup(&mut txn, &second, &first).is_err());
        }
        assert_eq!(std_fs::read_dir(&ordered[0]).unwrap().count(), 0);
        assert_eq!(std_fs::metadata(&stale).unwrap().ino(), inode);
        assert_eq!(std_fs::read(stale).unwrap(), b"inert foreign claim");
    }

    #[test]
    fn pristine_default_and_private_bearer_keep_stock_shape() {
        let work = tempfile::tempdir().unwrap();
        let state = work.path().join("state");
        let config_path = work.path().join("private").join("custom.json");
        let receipt = initialize(&config_path, &state).unwrap();
        receipt.verify().unwrap();
        let config: serde_json::Value =
            serde_json::from_slice(&std_fs::read(&config_path).unwrap()).unwrap();
        assert_eq!(
            config,
            json!({
                "version": 7, "stateDir": state, "auditLogPath": "",
                "trustedBudgetMultiplier": 2, "productUx": {"staleHours":24,"enableStateExport":true},
                "knowledge":{"maxBootstrapBytes":4096}, "computerControl":{"enabled":false},
                "deviceAccess":{"serial":{"enabled":false,"allowWrite":false,"approvedPorts":[]},
                                "ssh":{"enabled":false,"allowInput":false,"approvedHosts":[],"executable":""}},
                "machineAccess":{"enabled":false},
                "projectAccess":{"directFilesystem":false},
                "release":{"minimumReadinessScore":80,"requireHttpToken":true},
                "telemetry":{"diagnosticsEnabled":true,"endpoint":"","sampleRatio":1.0},
                "processEnvironment":{"allow":[]}, "extensions":{"sources":[]}, "workspaces":{},
            })
        );
        let env = std_fs::read_to_string(state.join(".env")).unwrap();
        let token = env
            .lines()
            .find_map(|line| {
                line.strip_prefix("REL_AI_MCP_TOKEN=\"")
                    .and_then(|v| v.strip_suffix('"'))
            })
            .unwrap();
        assert_eq!(token.len(), 43);
        assert_eq!(URL_SAFE_NO_PAD.decode(token).unwrap().len(), 32);
        assert!(env.lines().any(|line| line == "REL_AI_MCP_LOCAL_ONLY=1"));
        assert!(env.lines().any(|line| line == "REL_AI_MCP_PORT=3333"));
        assert!(!state.join("connection.json").exists());
        for path in [config_path.as_path(), &state.join(".env")] {
            assert_eq!(std_fs::metadata(path).unwrap().mode() & 0o7777, 0o600);
        }
        for path in [config_path.parent().unwrap(), &state] {
            assert_eq!(std_fs::metadata(path).unwrap().mode() & 0o7777, 0o700);
        }
        assert!(initialize(&config_path, &state).is_err());
        receipt.verify().unwrap();
        assert_eq!(std_fs::read_to_string(state.join(".env")).unwrap(), env);
    }

    #[test]
    fn any_existing_profile_backup_or_redirect_refuses_without_config_or_token() {
        let work = tempfile::tempdir().unwrap();
        let state = work.path().join("state");
        private_directory(&state);
        let config = work.path().join("fresh").join("local.json");
        let sentinel = state.join("connection.json.bak");
        std_fs::write(&sentinel, b"saved profile sentinel").unwrap();
        assert!(initialize(&config, &state).is_err());
        assert!(!config.parent().unwrap().exists());
        assert!(!state.join(".env").exists());
        assert_eq!(std_fs::read(&sentinel).unwrap(), b"saved profile sentinel");
        let linked = work.path().join("linked");
        symlink(&state, &linked).unwrap();
        assert!(initialize(&config, &linked).is_err());
        assert!(!state.join(".env").exists());
    }

    #[test]
    fn failed_second_publication_rolls_back_only_our_files() {
        let work = tempfile::tempdir().unwrap();
        let state = work.path().join("state");
        private_directory(&state);
        let preserved = state.join(".env");
        let mut txn = Transaction::default();
        let dir = open_directory(&state, Some(&mut txn)).unwrap();
        let config = state.join("config.json");
        publish(
            &mut txn,
            &dir,
            OsStr::new("config.json"),
            b"new config",
            SetupMode::Plain,
            || Ok(()),
        )
        .unwrap();
        // Model a second ordinary initializer winning the credential target.
        std_fs::write(&preserved, b"foreign credential sentinel").unwrap();
        assert!(
            publish(
                &mut txn,
                &dir,
                OsStr::new(".env"),
                b"new secret",
                SetupMode::Plain,
                || Ok(())
            )
            .is_err()
        );
        drop(txn);
        assert!(!config.exists());
        assert_eq!(
            std_fs::read(&preserved).unwrap(),
            b"foreign credential sentinel"
        );
        assert_eq!(std_fs::read_dir(&state).unwrap().count(), 1);
    }

    #[test]
    fn concurrent_pristine_requests_have_one_owner() {
        let work = tempfile::tempdir().unwrap();
        let state = work.path().join("state");
        private_directory(&state);
        let config = state.join("config.json");
        let barrier = std::sync::Barrier::new(2);
        let [first, second] = std::thread::scope(|scope| {
            let run = || {
                barrier.wait();
                initialize(&config, &state)
            };
            let first = scope.spawn(run);
            let second = scope.spawn(run);
            [first.join().unwrap(), second.join().unwrap()]
        });
        match (first, second) {
            (Ok(owner), Err(_)) | (Err(_), Ok(owner)) => owner.verify().unwrap(),
            _ => panic!("the pristine pair must have exactly one owner"),
        }
        assert_eq!(std_fs::read_dir(&state).unwrap().count(), 2);
    }

    #[test]
    fn replacement_after_handoff_is_refused_without_removing_the_replacement() {
        let work = tempfile::tempdir().unwrap();
        let state = work.path().join("state");
        let config = state.join("config.json");
        let receipt = initialize(&config, &state).unwrap();
        let previous = state.join("held");
        std_fs::rename(&config, &previous).unwrap();
        std_fs::write(&config, b"new owner's state").unwrap();
        assert!(receipt.verify().is_err());
        drop(receipt);
        assert_eq!(std_fs::read(&config).unwrap(), b"new owner's state");
        assert!(previous.is_file());
    }
}
