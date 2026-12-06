//! Read-only composite receipt for the native desktop's isolated setup fixture.
//! Existing owned locks/markers are required; this never reads .env, follows a
//! configured path, issues a grant, or runs another process.
use crate::onboarding::Store;
use axum::{
    Json, Router,
    body::to_bytes,
    extract::{Request, State},
    http::{HeaderMap, Method, StatusCode as S, header},
    response::{IntoResponse, Response},
    routing::any,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    net::{Ipv4Addr, SocketAddrV4},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::Arc,
};
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;

const LAUNCH: &str = ".relai-connection-fixture.json";
const REGISTRY: &str = ".relai-workspace-registry-fixture.json";
const LOCK: &str = ".rust-onboarding.lock";
const CONFIG: &str = "config.json";
const PROJECTS: [&str; 4] = ["alpha", "beta", "gamma", "delta"];
const ROUTE: &str = "/api/native/setup-summary";

const MAX_STATE: usize = 1024 * 1024;
type DirectoryId = (u64, u64);

struct Profile {
    directory: File,
    id: DirectoryId,
    uid: u32,
    display_path: PathBuf,
}
enum Slot {
    Missing,
    Invalid,
    Valid(Value),
}

fn unsafe_fixture() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Unsafe or incomplete synthetic setup fixture.",
    )
}
fn open_relative(parent: &File, name: &str, flags: libc::c_int) -> io::Result<File> {
    let name = CString::new(name).map_err(io::Error::other)?;
    // SAFETY: The directory fd stays borrowed, name is a valid NUL-terminated
    // fixed component, and O_CREAT is never used (therefore no mode argument).
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK | flags,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat just returned a new descriptor; File takes ownership.
    Ok(unsafe { File::from_raw_fd(fd) })
}
fn private_directory(file: &File, uid: u32) -> io::Result<DirectoryId> {
    let meta = file.metadata()?;
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
        return Err(unsafe_fixture());
    }
    Ok((meta.dev(), meta.ino()))
}
impl Profile {
    fn child(parent: &File, root: &Path, name: &str, uid: u32) -> io::Result<Self> {
        let directory = open_relative(parent, name, libc::O_DIRECTORY)?;
        let id = private_directory(&directory, uid)?;
        Ok(Self {
            directory,
            id,
            uid,
            display_path: root.join(name),
        })
    }
    fn still_owned(&self, parent: &File, name: &str) -> io::Result<()> {
        if self.id != private_directory(&open_relative(parent, name, libc::O_DIRECTORY)?, self.uid)?
        {
            return Err(unsafe_fixture());
        }
        Ok(())
    }
    fn private_file(&self, name: &str) -> io::Result<File> {
        let file = open_relative(&self.directory, name, 0)?;
        let m = file.metadata()?;
        if !m.is_file() || m.uid() != self.uid || m.mode() & 0o077 != 0 || m.nlink() != 1 {
            return Err(unsafe_fixture());
        }
        Ok(file)
    }
    fn read_slot(&self, name: &str) -> io::Result<Slot> {
        let file = match self.private_file(name) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Slot::Missing),
            other => other?,
        };
        let mut raw = Vec::new();
        file.take((MAX_STATE + 1) as u64).read_to_end(&mut raw)?;
        if raw.len() > MAX_STATE {
            return Err(unsafe_fixture());
        }
        match serde_json::from_slice::<Value>(&raw) {
            Ok(v) if v.is_object() => Ok(Slot::Valid(v)),
            _ => Ok(Slot::Invalid),
        }
    }
}

struct SharedLock(File);
impl Drop for SharedLock {
    fn drop(&mut self) {
        while matches!(self.0.unlock(),Err(e) if e.kind()==io::ErrorKind::Interrupted) {}
    }
}
fn shared_lock(store: &Profile) -> io::Result<SharedLock> {
    // File::try_lock_shared cooperates with the fixture writers' exclusive lock
    // on this same inode. Open read-only, without create or following links.
    let file = store.private_file(LOCK)?;
    match file.try_lock_shared() {
        Ok(()) => Ok(SharedLock(file)),
        Err(std::fs::TryLockError::WouldBlock) => Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "Synthetic setup fixture is busy.",
        )),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

fn object(store: &Profile, name: &str) -> io::Result<Value> {
    match store.read_slot(name)? {
        Slot::Valid(value) => Ok(value),
        _ => Err(unsafe_fixture()),
    }
}

struct SetupFlags {
    completed: bool,
    skipped: bool,
    migrated: bool,
    handoff_pending: bool,
}
impl SetupFlags {
    fn read(store: &Profile) -> io::Result<Self> {
        let value = match store.read_slot("onboarding.json")? {
            Slot::Valid(value) => value,
            Slot::Missing => Value::Null,
            Slot::Invalid => object(store, "onboarding.json.bak")?,
        };
        Ok(Self {
            completed: value["completed"] == true,
            skipped: value["skipped"] == true,
            migrated: value["migrated"] == true,
            handoff_pending: value["handoffPending"] == true,
        })
    }
    fn dto(&self) -> Value {
        json!({"completed":self.completed,"skipped":self.skipped,"migrated":self.migrated,
            "handoffPending":self.handoff_pending,"needsOnboarding":!self.completed&&!self.skipped})
    }
}
enum ConnectionMode {
    LocalOnly,
    RelinkPrepared,
}
impl ConnectionMode {
    fn read(store: &Profile) -> io::Result<Self> {
        let profile = object(store, "connection.json")?;
        let expected = store.display_path.join(CONFIG);
        if profile["host"] != "127.0.0.1"
            || profile["tunnelProvider"] != "openai-secure-mcp"
            || profile["configPath"].as_str() != expected.to_str()
            || profile["updatedAt"].as_str().is_none_or(|s| s.len() != 24)
            || profile.as_object().is_none_or(|map| {
                !map.keys().all(|k| {
                    matches!(
                        k.as_str(),
                        "host" | "tunnelProvider" | "configPath" | "updatedAt" | "tunnelId"
                    )
                })
            })
        {
            return Err(unsafe_fixture());
        }
        match profile.get("tunnelId") {
            None => Ok(Self::LocalOnly),
            Some(Value::String(value))
                if value
                    .strip_prefix("tunnel_fixture_non_live_")
                    .is_some_and(|s| {
                        s.len() == 43
                            && URL_SAFE_NO_PAD
                                .decode(s)
                                .is_ok_and(|bytes| bytes.len() == 32)
                    }) =>
            {
                Ok(Self::RelinkPrepared)
            }
            _ => Err(unsafe_fixture()),
        }
    }
    fn dto(&self) -> Value {
        let mode = match self {
            Self::LocalOnly => "local_only",
            Self::RelinkPrepared => "relink_prepared",
        };
        json!({"mode":mode,"liveConnectionVerified":false})
    }
}

fn aliases(store: &Profile) -> io::Result<Vec<String>> {
    let config = object(store, CONFIG)?;
    let expected_paths = PROJECTS.map(|name| store.display_path.join("projects").join(name));
    if !config_scope_matches(store, &config) {
        return Err(unsafe_fixture());
    }
    let records = config["workspaces"]
        .as_object()
        .filter(|map| map.len() <= PROJECTS.len())
        .ok_or_else(unsafe_fixture)?;
    let mut aliases = Vec::new();
    let mut used = HashSet::new();
    for (name, entry) in records {
        if !(1..=80).contains(&name.len())
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            || matches!(
                name.as_str(),
                "." | ".."
                    | "__proto__"
                    | "constructor"
                    | "prototype"
                    | "valueOf"
                    | "toString"
                    | "toLocaleString"
                    | "hasOwnProperty"
                    | "isPrototypeOf"
                    | "propertyIsEnumerable"
                    | "__defineGetter__"
                    | "__defineSetter__"
                    | "__lookupGetter__"
                    | "__lookupSetter__"
            )
            || entry["validationRules"] != json!({})
        {
            return Err(unsafe_fixture());
        }
        let paths = entry["sourcePaths"]
            .as_array()
            .filter(|p| !p.is_empty() && p.len() <= PROJECTS.len())
            .ok_or_else(unsafe_fixture)?;
        if paths.first().and_then(Value::as_str) != entry["path"].as_str() {
            return Err(unsafe_fixture());
        }
        for value in paths {
            let path = value.as_str().ok_or_else(unsafe_fixture)?;
            if !expected_paths.iter().any(|p| p.to_str() == Some(path)) || !used.insert(path) {
                return Err(unsafe_fixture());
            }
        }
        aliases.push(name.clone());
    }
    crate::workspace::alias_sort(&mut aliases);
    Ok(aliases)
}

fn config_scope_matches(store: &Profile, cfg: &Value) -> bool {
    cfg["version"] == 7
        && cfg["stateDir"].as_str() == store.display_path.to_str()
        && cfg["projectAccess"]["directFilesystem"] == false
        && cfg["computerControl"]["enabled"] == false
        && cfg["processEnvironment"]["allow"] == json!([])
        && cfg["extensions"]["sources"] == json!([])
        && cfg["telemetry"]["diagnosticsEnabled"] == false
}

pub struct SummaryEndpoint {
    parent: File,
    launcher: Profile,
    registry: Profile,
    token: String,
}
impl SummaryEndpoint {
    pub fn open(root: &Path, token: String) -> io::Result<Self> {
        if !(32..=256).contains(&token.len()) || !token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(unsafe_fixture());
        }
        if root.to_str().is_none() || !root.is_absolute() || !fs::symlink_metadata(root)?.is_dir() {
            return Err(unsafe_fixture());
        }
        let root = Store::open(root)?.root;
        let parent = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&root)?;
        // SAFETY: geteuid has no memory preconditions.
        let uid = unsafe { libc::geteuid() };
        private_directory(&parent, uid)?;
        // Pin both fixed owner-mode siblings before opening any child file.
        // No supplied URL, alias path or dynamically selected profile is opened.
        let launcher = Profile::child(&parent, &root, "launcher", uid)?;
        let registry = Profile::child(&parent, &root, "registry", uid)?;
        let endpoint = Self {
            parent,
            launcher,
            registry,
            token,
        };
        endpoint.snapshot()?;
        Ok(endpoint)
    }
    fn snapshot(&self) -> io::Result<Value> {
        self.launcher.still_owned(&self.parent, "launcher")?;
        self.registry.still_owned(&self.parent, "registry")?;
        let _launcher = shared_lock(&self.launcher)?;
        let _registry = shared_lock(&self.registry)?;
        // Validate both private fixture markers before reading settings.
        if object(&self.launcher, LAUNCH)?
            != json!({"format":1,"scope":"synthetic-launcher-no-live-connections"})
            || object(&self.registry, REGISTRY)?
                != json!({"format":1,"scope":"synthetic-metadata-only-workspace-registry"})
        {
            return Err(unsafe_fixture());
        }
        let launcher_cfg = object(&self.launcher, CONFIG)?;
        if !config_scope_matches(&self.launcher, &launcher_cfg)
            || launcher_cfg["workspaces"] != json!({})
        {
            return Err(unsafe_fixture());
        }
        let setup = SetupFlags::read(&self.launcher)?;
        let mode = ConnectionMode::read(&self.launcher)?;
        let workspaces = aliases(&self.registry)?;
        Ok(
            json!({"ok":true,"syntheticFixture":true,"setup":setup.dto(),"connection":mode.dto(),
            "workspaces":{"aliases":workspaces,"metadataOnly":true},"accessGranted":false}),
        )
    }
    pub fn router(self, port: u16) -> Router {
        Router::new()
            .route(ROUTE, any(handle))
            .with_state(Arc::new(Transport {
                source: self,
                host: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port).to_string(),
                permit: Arc::new(Semaphore::new(1)),
            }))
    }
}

struct Transport {
    source: SummaryEndpoint,
    host: String,
    permit: Arc<Semaphore>,
}
fn one<'a>(h: &'a HeaderMap, key: &str) -> Option<&'a str> {
    let mut values = h.get_all(key).iter();
    let first = values.next()?;
    if values.next().is_none() {
        first.to_str().ok()
    } else {
        None
    }
}
fn reply(status: S, value: Value) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}
fn deny(status: S, error: &str) -> Response {
    reply(status, json!({"ok":false,"error":error}))
}
async fn handle(State(transport): State<Arc<Transport>>, req: Request) -> Response {
    let headers = req.headers();
    if req.uri().query().is_some()
        || one(headers, "host") != Some(&transport.host)
        || headers.keys().any(|name| {
            let key = name.as_str();
            matches!(
                key,
                "origin" | "cookie" | "forwarded" | "via" | "proxy-authorization"
            ) || key.starts_with("x-forwarded-")
                || key.starts_with("sec-fetch-")
        })
    {
        return deny(
            S::FORBIDDEN,
            "Only direct native loopback requests are accepted.",
        );
    }
    let token = one(headers, "authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    if !bool::from(transport.source.token.as_bytes().ct_eq(token.as_bytes())) {
        let mut failed = deny(S::UNAUTHORIZED, "Unauthorized");
        failed.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            header::HeaderValue::from_static("Bearer"),
        );
        return failed;
    }
    if req.method() != Method::GET {
        let mut failed = deny(S::METHOD_NOT_ALLOWED, "Method not allowed.");
        failed
            .headers_mut()
            .insert(header::ALLOW, header::HeaderValue::from_static("GET"));
        return failed;
    }
    if to_bytes(req.into_body(), 0).await.is_err() {
        return deny(S::PAYLOAD_TOO_LARGE, "A request body is not accepted.");
    }
    let Ok(permit) = Arc::clone(&transport.permit).try_acquire_owned() else {
        return deny(S::SERVICE_UNAVAILABLE, "Synthetic setup fixture is busy.");
    };
    match tokio::task::spawn_blocking(move || {
        let _permit = permit;
        transport.source.snapshot()
    })
    .await
    {
        Ok(Ok(dto)) => reply(S::OK, dto),
        Ok(Err(error)) if error.kind() == io::ErrorKind::WouldBlock => {
            deny(S::SERVICE_UNAVAILABLE, "Synthetic setup fixture is busy.")
        }
        _ => deny(
            S::CONFLICT,
            "Synthetic setup fixture is incomplete or unsafe.",
        ),
    }
}
