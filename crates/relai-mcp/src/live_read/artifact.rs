//! Native ownership of the stock configured Read resource link and its MCP
//! redemption. URI claims are opaque, time-bound, principal-bound selectors;
//! they never replace current Workspace policy or descriptor custody.
use crate::workspace::{self, Workspace};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use relai_config_domain::{
    config::trim,
    epoch_millis, iso_from_epoch_millis,
    storage::{c_name, check_directory_owner, existing, own_regular, owner, stamp},
};
use relai_read_action::{
    ARTIFACT_STALE, ArtifactRequest, ConfiguredReadRoot, MAX_CONFIGURED_ARTIFACT_BYTES,
    profile_is_exclusive_to_service,
};
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    ffi::CStr,
    fs::{File, Metadata, Permissions},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    time::Duration,
};
use subtle::ConstantTimeEq;

pub(crate) const PREFIX: &str = "relai://artifact/";
const UNAVAILABLE: &str = "Rel.AI artifact resource is unavailable.";
const INVALID: &str = "Invalid Rel.AI artifact resource token.";
const EXPIRED: &str = "Rel.AI artifact resource has expired.";
// The installed transport receives only fixed categories. Invalid, absent,
// foreign and revoked resources are otherwise indistinguishable.
pub(super) fn installed_reply_code(error: &'static str) -> &'static str {
    match error {
        ARTIFACT_STALE => "ARTIFACT_RESOURCE_STALE",
        EXPIRED => "ARTIFACT_RESOURCE_EXPIRED",
        _ => "ARTIFACT_RESOURCE_UNAVAILABLE",
    }
}

const TTL_MS: u64 = 600_000;
const MAX_TOKEN: usize = 4096;
const MAX_KEY: u64 = 4096;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Claims {
    v: u8,
    w: String,
    p: String,
    h: String,
    s: u64,
    e: u64,
    f: String,
}

// This is the historical request-state key, not a second artifact secret.
const KEY_NAME: &CStr = c"request-state.key";
const STOCK_BYTES: usize = 44;
const PUBLICATION_RETRIES: usize = 12;

struct RequestKey {
    derived: [u8; 32],
    snapshot: Option<Metadata>, // None means the existing operator override.
}

impl RequestKey {
    fn same(&self, other: &Self) -> bool {
        self.snapshot.as_ref().map(stamp) == other.snapshot.as_ref().map(stamp)
            && bool::from(self.derived.ct_eq(&other.derived))
    }
}

fn derive_key(owned: &str) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(owned.as_bytes());
    hash.update(b"\0relai-artifact-resource-v1");
    hash.finalize().into()
}

fn might_be_finishing_publication(profile: &File) -> bool {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: this uses a held directory fd and a fixed C filename.
    if unsafe {
        libc::fstatat(
            profile.as_raw_fd(),
            KEY_NAME.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return false;
    }
    // SAFETY: fstatat succeeded and initialized the result.
    let stat = unsafe { stat.assume_init() };
    // The transitional Node writer links a fully written file, then unlinks
    // its private staged name. Wait briefly; never read with an extra link.
    // The previously observed second name may already have disappeared.
    stat.st_mode & libc::S_IFMT == libc::S_IFREG
        && stat.st_mode & 0o7777 == 0o600
        && stat.st_uid == owner()
        && matches!(stat.st_nlink, 1 | 2)
        && stat.st_size == STOCK_BYTES as libc::off_t
}

fn current_key(profile: &File) -> Result<Option<RequestKey>, &'static str> {
    if let Ok(explicit) = std::env::var("REL_AI_REQUEST_STATE_KEY") {
        let owned = trim(&explicit);
        if (32..=MAX_KEY as usize).contains(&owned.len()) {
            return Ok(Some(RequestKey {
                derived: derive_key(owned),
                snapshot: None,
            }));
        }
        if owned.len() > MAX_KEY as usize {
            return Err(UNAVAILABLE);
        }
    }
    let mut retries = PUBLICATION_RETRIES;
    let (mut file, before) = loop {
        match existing(profile, KEY_NAME) {
            Ok(Some(found)) => break found,
            Ok(None) => return Ok(None),
            Err(error)
                if error.kind() == io::ErrorKind::PermissionDenied
                    && retries > 0
                    && might_be_finishing_publication(profile) =>
            {
                retries -= 1;
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => return Err(UNAVAILABLE),
        }
    };
    if before.len() > MAX_KEY || before.mode() & 0o077 != 0 {
        return Err(UNAVAILABLE);
    }
    let mut bytes = Vec::with_capacity(before.len() as usize);
    let observed = (|| {
        (&mut file)
            .take(MAX_KEY + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| UNAVAILABLE)?;
        let after = own_regular(&file).map_err(|_| UNAVAILABLE)?;
        let (_, current) = existing(profile, KEY_NAME)
            .map_err(|_| UNAVAILABLE)?
            .ok_or(UNAVAILABLE)?;
        if bytes.len() as u64 != before.len()
            || stamp(&before) != stamp(&after)
            || stamp(&before) != stamp(&current)
        {
            return Err(UNAVAILABLE);
        }
        let owned = std::str::from_utf8(&bytes)
            .ok()
            .map(trim)
            .filter(|s| s.len() >= 32)
            .ok_or(UNAVAILABLE)?;
        Ok(Some(RequestKey {
            derived: derive_key(owned),
            snapshot: Some(before),
        }))
    })();
    bytes.fill(0);
    observed
}

fn publish_first_key(profile: &File) -> Result<RequestKey, &'static str> {
    if let Some(existing) = current_key(profile)? {
        profile.sync_all().map_err(|_| UNAVAILABLE)?;
        verify_key(profile, &existing)?;
        return Ok(existing);
    }
    check_directory_owner(profile).map_err(|_| UNAVAILABLE)?;
    let dir = profile.metadata().map_err(|_| UNAVAILABLE)?;
    if !dir.is_dir() || dir.mode() & 0o077 != 0 {
        return Err(UNAVAILABLE);
    }
    let pinned = format!("/proc/self/fd/{}", profile.as_raw_fd());
    let mut staged = tempfile::Builder::new()
        .prefix(".relai-request-key-")
        .tempfile_in(&pinned)
        .map_err(|_| UNAVAILABLE)?;
    staged
        .as_file()
        .set_permissions(Permissions::from_mode(0o600))
        .map_err(|_| UNAVAILABLE)?;

    let mut entropy = [0u8; 32];
    SystemRandom::new()
        .fill(&mut entropy)
        .map_err(|_| UNAVAILABLE)?;
    let mut encoded = [b'\n'; STOCK_BYTES];
    let format = URL_SAFE_NO_PAD.encode_slice(entropy, &mut encoded[..STOCK_BYTES - 1]);
    entropy.fill(0);
    if !matches!(format, Ok(length) if length == STOCK_BYTES - 1) {
        return Err(UNAVAILABLE);
    }
    let written = staged
        .write_all(&encoded)
        .and_then(|()| staged.as_file().sync_all());
    encoded.fill(0);
    written.map_err(|_| UNAVAILABLE)?;

    let stage_name =
        c_name(staged.path().file_name().ok_or(UNAVAILABLE)?).map_err(|_| UNAVAILABLE)?;
    let before = own_regular(staged.as_file()).map_err(|_| UNAVAILABLE)?;
    let (_, current) = existing(profile, &stage_name)
        .map_err(|_| UNAVAILABLE)?
        .ok_or(UNAVAILABLE)?;
    if before.mode() & 0o7777 != 0o600
        || before.len() != STOCK_BYTES as u64
        || stamp(&before) != stamp(&current)
    {
        return Err(UNAVAILABLE);
    }
    // SAFETY: both C names are interpreted in the same checked, private
    // directory fd. The kernel never replaces an existing key.
    let published = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            profile.as_raw_fd(),
            stage_name.as_ptr(),
            profile.as_raw_fd(),
            KEY_NAME.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    } == 0;
    if !published && io::Error::last_os_error().kind() != io::ErrorKind::AlreadyExists {
        return Err(UNAVAILABLE);
    }
    let published_identity = (before.dev(), before.ino());
    drop(staged);
    profile.sync_all().map_err(|_| UNAVAILABLE)?;
    let winner = current_key(profile)?.ok_or(UNAVAILABLE)?;
    if published
        && !winner
            .snapshot
            .as_ref()
            .is_some_and(|named| (named.dev(), named.ino()) == published_identity)
    {
        return Err(UNAVAILABLE);
    }
    Ok(winner)
}

fn verify_key(profile: &File, expected: &RequestKey) -> Result<(), &'static str> {
    if current_key(profile)?.is_some_and(|current| current.same(expected)) {
        Ok(())
    } else {
        Err(UNAVAILABLE)
    }
}

fn aead(key: &[u8; 32]) -> Result<LessSafeKey, &'static str> {
    UnboundKey::new(&AES_256_GCM, key)
        .map(LessSafeKey::new)
        .map_err(|_| UNAVAILABLE)
}

fn seal(claims: &Claims, key: &[u8; 32]) -> Result<String, &'static str> {
    let mut iv = [0; 12];
    SystemRandom::new().fill(&mut iv).map_err(|_| UNAVAILABLE)?;
    let mut bytes = serde_json::to_vec(claims).map_err(|_| UNAVAILABLE)?;
    let tag = aead(key)?
        .seal_in_place_separate_tag(Nonce::assume_unique_for_key(iv), Aad::empty(), &mut bytes)
        .map_err(|_| UNAVAILABLE)?;
    // Node's released wire layout puts the detached AEAD tag before ciphertext.
    let mut token = iv.to_vec();
    token.extend_from_slice(tag.as_ref());
    token.extend_from_slice(&bytes);
    let encoded = URL_SAFE_NO_PAD.encode(token);
    if encoded.len() > MAX_TOKEN {
        return Err(UNAVAILABLE);
    }
    Ok(format!("{PREFIX}{encoded}"))
}

fn unseal(uri: &str, key: &[u8; 32]) -> Result<Claims, &'static str> {
    let token = uri.strip_prefix(PREFIX).ok_or(INVALID)?;
    if !(40..=MAX_TOKEN).contains(&token.len()) {
        return Err(INVALID);
    }
    let bytes = URL_SAFE_NO_PAD.decode(token).map_err(|_| INVALID)?;
    if bytes.len() < 29 || URL_SAFE_NO_PAD.encode(&bytes) != token {
        return Err(INVALID);
    }
    let iv: [u8; 12] = bytes[..12].try_into().map_err(|_| INVALID)?;
    let mut body = bytes[28..].to_vec();
    body.extend_from_slice(&bytes[12..28]);
    let decrypted = aead(key)?
        .open_in_place(Nonce::assume_unique_for_key(iv), Aad::empty(), &mut body)
        .map_err(|_| INVALID)?;
    let claims: Claims = serde_json::from_slice(decrypted).map_err(|_| INVALID)?;
    if claims.v != 1
        || claims.s > MAX_CONFIGURED_ARTIFACT_BYTES
        || claims.w.is_empty()
        || claims.p.is_empty()
        || claims.h.len() != 64
        || !crate::live_read::fingerprint_valid(&claims.f)
    {
        return Err(INVALID);
    }
    Ok(claims)
}

fn media_type(label: &str) -> &'static str {
    match Path::new(label)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "gz" => "application/gzip",
        "json" => "application/json",
        "csv" => "text/csv",
        "txt" => "text/plain",
        "md" => "text/markdown",
        "html" => "text/html",
        "css" => "text/css",
        "js" => "text/javascript",
        "wasm" => "application/wasm",
        "apk" => "application/vnd.android.package-archive",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
}

fn scope_ready(config: &Value, profile: &File) -> Result<(), &'static str> {
    if !profile_is_exclusive_to_service(config, profile) {
        return Err(UNAVAILABLE);
    }
    Ok(())
}

pub(super) fn target(args: &Map<String, Value>) -> Result<&str, &'static str> {
    if args.keys().any(|k| {
        !matches!(
            k.as_str(),
            "workspace"
                | "work_id"
                | "independent"
                | "asResource"
                | "paths"
                | "maxBytes"
                | "guidanceMode"
                | "maxEntries"
        )
    }) {
        return Err(
            "relai_read asResource cannot be combined with skill, outputRef, ranges, startLine, or endLine.",
        );
    }
    args.get("paths")
        .and_then(Value::as_array)
        .filter(|paths| paths.len() == 1)
        .and_then(|paths| paths[0].as_str())
        .ok_or("relai_read asResource requires exactly one file in paths.")
}

pub(super) fn issue(
    args: &Map<String, Value>,
    config: &Value,
    workspace: &Workspace,
    root: &ConfiguredReadRoot,
    profile: &File,
    fingerprint: &str,
    configured_private_paths: Option<&[PathBuf]>,
) -> Result<Value, &'static str> {
    let path = target(args)?;
    scope_ready(config, profile)?;
    let observed_key = current_key(profile)?;
    let observed = root.artifact(
        path,
        &config["workspaces"][&workspace.alias],
        profile,
        ArtifactRequest::Issue,
        configured_private_paths,
    )?;
    scope_ready(config, profile)?;
    // Only an authentic, authorized file that was actually observed may
    // bootstrap the profile signer. Redemption never writes a key.
    let signing_key = match observed_key {
        Some(existing) => existing,
        None => publish_first_key(profile)?,
    };
    verify_key(profile, &signing_key)?;
    let expiry = epoch_millis()
        .ok()
        .and_then(|now| now.checked_add(TTL_MS))
        .ok_or(UNAVAILABLE)?;
    let claims = Claims {
        v: 1,
        w: workspace.alias.clone(),
        p: observed.label,
        h: observed.sha256,
        s: observed.bytes,
        e: expiry,
        f: fingerprint.to_owned(),
    };
    let uri = seal(&claims, &signing_key.derived)?;
    verify_key(profile, &signing_key)?;
    let mime = media_type(&claims.p);
    let name = claims.p.rsplit('/').next().unwrap_or("artifact");
    let expires = iso_from_epoch_millis(claims.e).map_err(|_| UNAVAILABLE)?;
    let link = json!({"type":"resource_link","uri":uri,"name":name,"mimeType":mime,
        "size":claims.s,"description":format!("Rel.AI workspace artifact from {}", workspace.alias)});
    Ok(json!({
        "isError":false, "content":[{"type":"text","text":"Read 1 item(s)."}, link],
        "structuredContent":{
            "ok":true,"workspace":workspace.alias,
            "items":[{"type":"artifact","path":claims.p,"sha256":claims.h,"bytes":claims.s,
                "mimeType":mime,"name":name,"expiresAt":expires,"resourceUri":uri}],
            "resourceLink":link,"skipped":[],"requestedCount":1,"returnedCount":1
        }
    }))
}

pub(super) fn redeem(
    uri: &str,
    config: &Value,
    profile: &File,
    fingerprint: &str,
    aliases: &BTreeSet<String>,
    configured_private_paths: Option<&[PathBuf]>,
) -> Result<Value, &'static str> {
    scope_ready(config, profile)?;
    let signing_key = current_key(profile)?.ok_or(UNAVAILABLE)?;
    let claims = unseal(uri, &signing_key.derived)?;
    if !bool::from(claims.f.as_bytes().ct_eq(fingerprint.as_bytes()))
        || !aliases.contains(&claims.w)
    {
        return Err(UNAVAILABLE);
    }
    let workspace = workspace::resolve(config, &claims.w).map_err(|_| UNAVAILABLE)?;
    if workspace.alias != claims.w {
        return Err(UNAVAILABLE);
    }
    let configured = &config["workspaces"][&workspace.alias];
    let root = ConfiguredReadRoot::admit(configured, &workspace.root, profile)?;
    // An expired link is a distinct refusal only for its current authorized
    // principal and workspace, never a test for another principal's token.
    let verify_scope = || {
        root.verify(profile)?;
        scope_ready(config, profile)?;
        verify_key(profile, &signing_key)
    };
    if claims.e <= epoch_millis().map_err(|_| UNAVAILABLE)? {
        verify_scope()?;
        return Err(EXPIRED);
    }
    let artifact = root.artifact(
        &claims.p,
        configured,
        profile,
        ArtifactRequest::Redeem {
            bytes: claims.s,
            sha256: &claims.h,
        },
        configured_private_paths,
    );
    // Recheck custody before disclosing even a stale/expired category.
    verify_scope()?;
    let artifact = artifact?;
    if claims.e <= epoch_millis().map_err(|_| UNAVAILABLE)? {
        return Err(EXPIRED);
    }
    if artifact.label != claims.p {
        return Err(UNAVAILABLE);
    }
    let blob = artifact.blob.ok_or(UNAVAILABLE)?;
    Ok(
        json!({"contents":[{"uri":uri,"mimeType":media_type(&claims.p),"blob":blob}],
        "ttlMs":0,"cacheScope":"private"}),
    )
}
