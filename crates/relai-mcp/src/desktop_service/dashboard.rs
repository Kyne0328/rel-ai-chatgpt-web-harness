//! Private client for the supervised service's existing Dashboard writer.
//! The renderer supplies neither a URL, cookie, bearer, profile nor file path.
//! Every request is bounded and tied to the same still-live child. Never
//! retry writes: losing a response is not proof that a save failed.
use super::{ServiceState, ServiceSupervisor, canonical_matches, read_saved_auth};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

mod browser;
pub use browser::BrowserStatus;
mod running_commands;
pub use running_commands::RunningCommands;
mod devices;
pub use devices::DevicePolicy;
mod diagnostics;
mod activity;
mod analytics;
pub use analytics::MonthlyAnalytics;
pub use activity::RecentActivity;
mod extensions;
pub use extensions::InstalledExtension;
mod tasks;
mod tools;
pub use tasks::{
    PreparedTaskControl, TaskChanges, TaskChangesRequest, TaskControl, TaskControlResult,
    TaskCursor, TaskPage,
};
pub use tools::CatalogTool;

const MAX_HEADERS: usize = 16 * 1024;
const MAX_REPLY: usize = 8 * 1024 * 1024;
const MAX_REQUEST: usize = 128 * 1024;
const COOKIE: &str = "relai_dashboard_session=";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum DashboardSave {
    Saved,
    Conflict,
    Unavailable,
    Unconfirmed,
    Busy,
    Invalid,
    Cancelled,
}

type Checked<T> = Result<T, DashboardSave>;
use DashboardSave::{Busy, Cancelled, Conflict, Invalid, Saved, Unavailable, Unconfirmed};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Owner {
    pid: u32,
    port: u16,
}

impl Owner {
    fn current(service: &mut ServiceSupervisor) -> Checked<Self> {
        let status = service.status();
        if status.state != ServiceState::Running {
            return Err(Unavailable);
        }
        Ok(Self {
            pid: service.child.as_ref().ok_or(Unavailable)?.id(),
            port: status.port.ok_or(Unavailable)?,
        })
    }

    fn check(self, service: &mut ServiceSupervisor) -> Checked<()> {
        (Self::current(service)? == self)
            .then_some(())
            .ok_or(Unavailable)
    }

    // Caller supplies only private, typed routes below. No URL parsing, DNS,
    // proxies, redirects, retries or unbounded keep-alive connections.
    fn exchange(
        self,
        service: &mut ServiceSupervisor,
        route: Route<'_>,
    ) -> Checked<(String, Value)> {
        let port = self.port;
        let mut socket = TcpStream::connect_timeout(
            &SocketAddr::from(([127, 0, 0, 1], port)),
            Duration::from_secs(1),
        )
        .map_err(|_| Unavailable)?;
        let deadline = Instant::now() + Duration::from_secs(8);
        socket
            .set_write_timeout(Some(Duration::from_secs(2)))
            .map_err(|_| Unavailable)?;
        let request = route.encode(port)?;
        self.check(service)?;
        let uncertain = if route.body().is_some() {
            Unconfirmed
        } else {
            Unavailable
        };
        socket
            .write_all(request.as_bytes())
            .map_err(|_| uncertain)?;
        let mut data = Vec::with_capacity(4096);
        let mut buf = [0u8; 8192];
        let login = matches!(route, Route::Login(_));
        let max_reply = match route {
            Route::Browser(..) | Route::RunningCommands(..) => browser::LIMIT,
            Route::Devices(_) => devices::LIMIT,
            Route::Activity(_) => activity::MAX_REPLY,
            Route::Analytics(..) => MAX_HEADERS + 4096,
            Route::Tools(_) => MAX_HEADERS + tools::BODY_LIMIT,
            Route::Extensions(_) => extensions::LIMIT,
            _ => MAX_REPLY,
        };
        let mut headers_done = false;
        loop {
            let left = deadline
                .checked_duration_since(Instant::now())
                .ok_or(uncertain)?;
            socket.set_read_timeout(Some(left)).map_err(|_| uncertain)?;
            let len = socket.read(&mut buf).map_err(|_| uncertain)?;
            if len == 0 {
                break;
            }
            let start = data.len().saturating_sub(3);
            data.extend_from_slice(&buf[..len]);
            if data.len() > max_reply {
                return Err(uncertain);
            }
            if !headers_done {
                headers_done = data[start..].windows(4).any(|v| v == b"\r\n\r\n");
                if headers_done && login {
                    break;
                } // no HTML consumed
                if !headers_done && data.len() > MAX_HEADERS {
                    return Err(uncertain);
                }
            }
        }
        self.check(service).map_err(|_| uncertain)?;
        route.decode(&data, uncertain)
    }
}

enum Route<'a> {
    Browser(&'a str, &'a str),
    RunningCommands(&'a str, &'a str),
    Devices(&'a str),
    Login(&'a str),
    Telemetry(&'a str, Option<&'a Value>),
    Tools(&'a str),
    Projects(&'a str),
    Activity(&'a str),
    Analytics(&'a str, &'a str, &'a str),
    Tasks(&'a str, Option<&'a TaskCursor>),
    TaskChanges(&'a str, &'a str),
    Extensions(&'a str),
    Save(&'a str, &'a Value),
    Control(&'a str, &'a Value),
}

impl Route<'_> {
    fn body(&self) -> Option<&Value> {
        match self {
            Self::Telemetry(_, value) => *value,
            Self::Save(_, value) | Self::Control(_, value) => Some(value),
            _ => None,
        }
    }

    fn encode(&self, port: u16) -> Checked<String> {
        use std::fmt::Write;
        let host = format!("127.0.0.1:{port}");
        let mut msg = match self {
            Self::Telemetry(session, None) => {
                format!("GET /api/telemetry HTTP/1.1\r\nCookie: {COOKIE}{session}\r\n")
            }
            Self::Telemetry(session, Some(_)) => format!(
                "POST /api/telemetry HTTP/1.1\r\nCookie: {COOKIE}{session}\r\nOrigin: http://{host}\r\n"
            ),
            Self::Browser(..) | Self::RunningCommands(..) => return browser::request(port, self),
            Self::Devices(session) => {
                format!("GET /api/devices HTTP/1.1\r\nCookie: {COOKIE}{session}\r\n")
            }
            Self::Login(token) => {
                if token.is_empty() || token.len() > 4096 {
                    return Err(Unavailable);
                }
                let mut url = String::from("GET /dashboard?token=");
                for byte in token.bytes() {
                    write!(&mut url, "%{byte:02X}").map_err(|_| Unavailable)?;
                }
                url.push_str(" HTTP/1.1\r\n");
                url
            }
            Self::Tools(session) => {
                format!("GET /api/tools HTTP/1.1\r\nCookie: {COOKIE}{session}\r\n")
            }
            Self::Projects(session) => {
                format!(
                    "GET /api/dashboard/v10?projection=project-settings HTTP/1.1\r\nCookie: {COOKIE}{session}\r\n"
                )
            }
            Self::Activity(session) => format!(
                "GET /api/logs?limit={} HTTP/1.1\r\nCookie: {COOKIE}{session}\r\n",
                activity::LIMIT
            ),
            Self::Analytics(session, token, month) => {
                if !analytics::valid_month(month) || token.is_empty() || token.len() > 4096
                    || !token.bytes().all(|b| b.is_ascii_graphic()) {
                    return Err(Invalid);
                }
                format!("GET /api/native/monthly-analytics?month={month} HTTP/1.1\r\nCookie: {COOKIE}{session}\r\nAuthorization: Bearer {token}\r\n")
            }
            Self::Tasks(session, cursor) => format!(
                "GET {} HTTP/1.1\r\nCookie: {COOKIE}{session}\r\n",
                tasks::query(*cursor)?
            ),
            Self::TaskChanges(session, id) => {
                if !crate::installed_action_protocol::uuid(id) {
                    return Err(Invalid);
                }
                format!("GET /api/tasks/files?task={id} HTTP/1.1\r\nCookie: {COOKIE}{session}\r\n")
            }
            Self::Control(session, _) => format!(
                "POST /api/tasks/control HTTP/1.1\r\nCookie: {COOKIE}{session}\r\nOrigin: http://{host}\r\n"
            ),
            Self::Extensions(session) => {
                format!("GET /api/extensions/installed HTTP/1.1\r\nCookie: {COOKIE}{session}\r\n")
            }
            Self::Save(session, _) => format!(
                "POST /api/workspaces HTTP/1.1\r\nCookie: {COOKIE}{session}\r\nOrigin: http://{host}\r\n"
            ),
        };
        write!(&mut msg, "Host: {host}\r\nConnection: close\r\n").map_err(|_| Unavailable)?;
        if let Some(payload) = self.body() {
            let body = serde_json::to_string(payload).map_err(|_| Invalid)?;
            write!(
                &mut msg,
                "Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .map_err(|_| Invalid)?;
        } else {
            msg.push_str("\r\n");
        }
        if msg.len() > MAX_REQUEST {
            return Err(Invalid);
        }
        Ok(msg)
    }

    fn decode(&self, data: &[u8], failure: DashboardSave) -> Checked<(String, Value)> {
        let mut headers = [httparse::EMPTY_HEADER; 64];
        let mut response = httparse::Response::new(&mut headers);
        let httparse::Status::Complete(end) = response.parse(data).map_err(|_| failure)? else {
            return Err(failure);
        };
        if end > MAX_HEADERS || response.version != Some(1) {
            return Err(failure);
        }
        if matches!(response.code, Some(401 | 403)) {
            return Err(Unavailable);
        }
        let unique = |name: &str| {
            let mut iter = response
                .headers
                .iter()
                .filter(|h| h.name.eq_ignore_ascii_case(name));
            let value = iter.next().ok_or(failure)?.value;
            if iter.next().is_some() {
                return Err(failure);
            }
            std::str::from_utf8(value).map_err(|_| failure)
        };
        if matches!(self, Self::Browser(..) | Self::RunningCommands(..)) {
            if response.code != Some(200)
                || data.len() > browser::LIMIT
                || unique("content-type")?.split(';').next() != Some("application/json")
            {
                return Err(Unavailable);
            }
            return Ok((
                String::new(),
                browser::response(response.headers, &data[end..])?,
            ));
        }
        let session = unique("set-cookie")?
            .strip_prefix(COOKIE)
            .and_then(|v| v.strip_suffix("; HttpOnly; SameSite=Strict; Path=/; Max-Age=43200"))
            .filter(|s| {
                s.len() == 43
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            })
            .ok_or(failure)?;
        let media = unique("content-type")?.split(';').next().ok_or(failure)?;
        match self {
            Self::Login(_) if response.code == Some(200) && media == "text/html" => {
                return Ok((session.to_owned(), Value::Null));
            }
            Self::Login(_) => return Err(failure),
            Self::Telemetry(expected, _)
            | Self::Devices(expected)
            | Self::Tools(expected)
            | Self::Projects(expected)
            | Self::Activity(expected)
            | Self::Analytics(expected, _, _)
            | Self::Tasks(expected, _)
            | Self::TaskChanges(expected, _)
            | Self::Extensions(expected)
            | Self::Save(expected, _)
            | Self::Control(expected, _)
                if *expected != session =>
            {
                return Err(failure);
            }
            _ => (),
        }
        let body = &data[end..];
        if media != "application/json"
            || unique("content-length")? != body.len().to_string()
            || response
                .headers
                .iter()
                .any(|h| h.name.eq_ignore_ascii_case("transfer-encoding"))
        {
            return Err(failure);
        }
        // Only GET /api/tools returns a bare array. Never relax the usual
        // acknowledgement required for any other Dashboard route.
        let catalog = matches!(self, Self::Tools(_));
        if catalog
            && (body.len() > tools::BODY_LIMIT
                || response
                    .headers
                    .iter()
                    .any(|h| h.name.eq_ignore_ascii_case("content-encoding")))
        {
            return Err(failure);
        }
        let value: Value = serde_json::from_slice(body).map_err(|_| failure)?;
        match response.code {
            Some(200) if catalog && value.is_array() => Ok((session.to_owned(), value)),
            Some(200) if !catalog && value["ok"] == true => Ok((session.to_owned(), value)),
            Some(409) => Err(Conflict),
            Some(423) => Err(Busy),
            Some(400 | 422) => Err(Invalid),
            _ => Err(failure),
        }
    }
}

// Deliberately non-serializable. Its credential never crosses the Tauri bridge.
struct Dashboard {
    owner: Owner,
    cookie: String,
}

impl Dashboard {
    fn login(service: &mut ServiceSupervisor, state: &Path) -> Checked<Self> {
        let owner = Owner::current(service)?;
        let token = read_saved_auth(state).map_err(|_| Unavailable)?;
        let (cookie, _) = owner.exchange(service, Route::Login(&token))?;
        Ok(Self { owner, cookie })
    }

    fn projects(&self, service: &mut ServiceSupervisor) -> Checked<Value> {
        let (_, mut data) = self
            .owner
            .exchange(service, Route::Projects(&self.cookie))?;
        Ok(data["config"].take())
    }

    fn reauthorize(&self, service: &mut ServiceSupervisor, state: &Path) -> Checked<()> {
        self.owner.check(service)?;
        let token = read_saved_auth(state).map_err(|_| Unavailable)?;
        if super::request_status(self.owner.port, "/mcp", Some(&token)) != Ok(405) {
            return Err(Unavailable);
        }
        Ok(())
    }

    fn save(&self, service: &mut ServiceSupervisor, payload: &Value) -> Checked<Value> {
        let (_, mut data) = self
            .owner
            .exchange(service, Route::Save(&self.cookie, payload))?;
        Ok(data["config"].take())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FolderChange {
    Keep,
    ReplacePrimary,
    AddSource,
    Only,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum ProjectChange {
    Create {
        alias: String,
    },
    Edit {
        original: String,
        alias: String,
        folders: FolderChange,
    },
}

pub struct PreparedProject {
    session: Dashboard,
    alias: String,
    original: Option<String>,
    prior: Vec<String>,
    change: FolderChange,
}

impl PreparedProject {
    /// No renderer-provided title, path, initial directory, or file filter.
    pub fn picker_title(&self) -> Option<String> {
        let intent = match self.change {
            FolderChange::Keep => return None,
            FolderChange::ReplacePrimary => "Choose a new primary folder for",
            FolderChange::AddSource => "Add a source folder to",
            FolderChange::Only if self.original.is_some() => "Replace all folders for",
            FolderChange::Only => "Choose the folder for",
        };
        Some(format!("{intent} {}", self.alias))
    }
}

fn valid_alias(alias: &str) -> bool {
    (1..=80).contains(&alias.len())
        && alias
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        && !matches!(
            alias,
            "." | ".."
                | "__proto__"
                | "prototype"
                | "constructor"
                | "toString"
                | "valueOf"
                | "hasOwnProperty"
                | "toLocaleString"
                | "propertyIsEnumerable"
                | "isPrototypeOf"
                | "__defineGetter__"
                | "__defineSetter__"
                | "__lookupGetter__"
                | "__lookupSetter__"
        )
}

fn sources(config: &Value, alias: &str) -> Checked<Option<Vec<String>>> {
    let rows = config["workspaces"].as_array().ok_or(Unavailable)?;
    let mut found = rows.iter().filter(|row| row["alias"] == alias);
    let Some(row) = found.next() else {
        return Ok(None);
    };
    if found.next().is_some() {
        return Err(Unavailable);
    }
    let paths = row["sourcePaths"].as_array().ok_or(Unavailable)?;
    if paths.is_empty() || paths.len() > 32 || paths[0] != row["path"] {
        return Err(Unavailable);
    }
    paths
        .iter()
        .map(|v| {
            v.as_str()
                .filter(|s| {
                    s.len() <= 4096
                        && Path::new(s).is_absolute()
                        && s.trim() == *s
                        && !s.chars().any(char::is_control)
                })
                .map(str::to_owned)
                .ok_or(Unavailable)
        })
        .collect::<Checked<Vec<_>>>()
        .map(Some)
}

fn selected_folder(path: &Path, state: &Path) -> Checked<String> {
    let raw = path.to_str().ok_or(Invalid)?;
    if raw.len() > 4096
        || raw.trim() != raw
        || raw.chars().any(char::is_control)
        || raw.starts_with("//")
        || raw.starts_with(r"\\")
        || relai_config_domain::workspace_root(raw, "Project folder").map_err(|_| Invalid)? != path
    {
        return Err(Invalid);
    }
    let canonical = fs::canonicalize(path).map_err(|_| Invalid)?;
    let metadata = fs::symlink_metadata(path).map_err(|_| Invalid)?;
    let state = fs::canonicalize(state).map_err(|_| Unavailable)?;
    if !metadata.is_dir()
        || metadata.is_symlink()
        || !canonical_matches(path, &canonical)
        || state.ancestors().any(|p| canonical_matches(&canonical, p))
        || canonical.ancestors().any(|p| canonical_matches(&state, p))
    {
        return Err(Invalid);
    }
    Ok(raw.to_owned())
}

fn access(config: &Value) -> Checked<bool> {
    config["projectAccess"]["directFilesystem"]
        .as_bool()
        .ok_or(Unavailable)
}

impl ServiceSupervisor {
    pub fn prepare_project(
        &mut self,
        state: &Path,
        request: ProjectChange,
    ) -> Checked<PreparedProject> {
        let (alias, original, change) = match request {
            ProjectChange::Create { alias } => (alias, None, FolderChange::Only),
            ProjectChange::Edit {
                original,
                alias,
                folders,
            } => (alias, Some(original), folders),
        };
        if !valid_alias(&alias) || original.as_deref().is_some_and(|s| !valid_alias(s)) {
            return Err(Invalid);
        }
        let session = Dashboard::login(self, state)?;
        let config = session.projects(self)?;
        if original.as_ref() != Some(&alias) && sources(&config, &alias)?.is_some() {
            return Err(Conflict);
        }
        let prior = match &original {
            Some(name) => sources(&config, name)?.ok_or(Conflict)?,
            None => vec![],
        };
        if matches!(change, FolderChange::AddSource) && prior.len() >= 32 {
            return Err(Invalid);
        }
        if matches!(change, FolderChange::Keep) && original.as_ref() == Some(&alias) {
            return Err(Invalid);
        }
        Ok(PreparedProject {
            session,
            alias,
            original,
            prior,
            change,
        })
    }

    /// Called only by the desktop after its own native picker returns. A
    /// service restart, changed saved credential or concurrent edit fails closed.
    pub fn save_project(
        &mut self,
        state: &Path,
        prepared: PreparedProject,
        selected: Option<PathBuf>,
    ) -> DashboardSave {
        self.commit_project(state, prepared, selected)
            .map_or_else(|e| e, |_| Saved)
    }

    fn commit_project(
        &mut self,
        state: &Path,
        prepared: PreparedProject,
        selected: Option<PathBuf>,
    ) -> Checked<()> {
        let PreparedProject {
            session,
            alias,
            original,
            prior,
            change,
        } = prepared;
        let mut paths = prior.clone();
        match (change, selected) {
            (FolderChange::Keep, None) => (),
            (FolderChange::Keep, Some(_)) => return Err(Invalid),
            (_, None) => return Err(Cancelled),
            (change, Some(path)) => {
                let folder = selected_folder(&path, state)?;
                match change {
                    FolderChange::Only => paths = vec![folder],
                    FolderChange::ReplacePrimary => paths[0] = folder,
                    FolderChange::AddSource => paths.push(folder),
                    FolderChange::Keep => return Err(Invalid),
                }
            }
        }
        if paths.iter().enumerate().any(|(i, path)| {
            paths[..i]
                .iter()
                .any(|other| canonical_matches(Path::new(other), Path::new(path)))
        }) {
            return Err(Conflict);
        }
        session.reauthorize(self, state)?;
        let mut payload = json!({"action":"upsert", "alias":alias,
            "mode":"create", "expectedSourcePaths":null, "path":paths[0], "sourcePaths":paths, "enforceUniquePath":true});
        if let Some(name) = &original {
            payload["originalAlias"] = json!(name);
            payload["mode"] = json!("update");
            payload["expectedSourcePaths"] = json!(prior);
        }
        let config = session.save(self, &payload)?;
        if sources(&config, &alias).map_err(|_| Unconfirmed)?.as_ref() != Some(&paths)
            || original
                .as_ref()
                .is_some_and(|name| name != &alias && !matches!(sources(&config, name), Ok(None)))
        {
            return Err(Unconfirmed);
        }
        Ok(())
    }

    pub fn set_project_access(
        &mut self,
        state: &Path,
        expected: bool,
        enabled: bool,
    ) -> DashboardSave {
        let mut save = || -> Checked<()> {
            if expected == enabled {
                return Err(Invalid);
            }
            let session = Dashboard::login(self, state)?;
            if access(&session.projects(self)?)? != expected {
                return Err(Conflict);
            }
            session.reauthorize(self, state)?;
            let config = session.save(
                self,
                &json!({
                    "action":"project_access",
                    "expectedDirectFilesystem":expected,
                    "directFilesystem":enabled,
                }),
            )?;
            if access(&config) != Ok(enabled)
                || session.projects(self).and_then(|config| access(&config)) != Ok(enabled)
            {
                return Err(Unconfirmed);
            }
            Ok(())
        };
        save().map_or_else(|e| e, |_| Saved)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod changes_fixture;
#[cfg(all(test, target_os = "linux"))]
mod control_fixture;

#[cfg(test)]
mod tests {
    use super::super::{NodeServiceCommand, ServiceLaunchOptions};
    use super::*;

    fn create(alias: &str) -> ProjectChange {
        ProjectChange::Create {
            alias: alias.into(),
        }
    }

    fn edit(original: &str, alias: &str, folders: FolderChange) -> ProjectChange {
        ProjectChange::Edit {
            original: original.into(),
            alias: alias.into(),
            folders,
        }
    }

    #[test]
    fn project_ipc_cannot_request_paths_transport_or_arbitrary_mutations() {
        for value in [
            json!({"action":"create","alias":"abc","path":"/tmp/anything"}),
            json!({"action":"create","alias":"abc","url":"http://example.invalid"}),
            json!({"action":"delete","alias":"abc"}),
            json!({"action":"edit","original":"abc","alias":"def","folders":"only","sourcePaths":[]}),
            json!({"action":"project_access","directFilesystem":true}),
            json!({"action":"edit","original":"abc","alias":"def","folders":"https://example.invalid"}),
        ] {
            assert!(serde_json::from_value::<ProjectChange>(value).is_err());
        }
        for name in [
            "",
            ".",
            "..",
            "anything/else",
            "A B",
            "__proto__",
            "constructor",
            "aliases\n",
        ] {
            assert!(!valid_alias(name));
        }
        assert!(valid_alias("My.repo-2026_1"));
        assert_eq!(
            serde_json::to_value(Saved).unwrap(),
            json!({"state":"saved"})
        );
        assert_eq!(
            serde_json::to_value(Unconfirmed).unwrap(),
            json!({"state":"unconfirmed"})
        );
    }

    #[test]
    fn rejects_ambiguous_session_headers_or_framing() {
        let sid = "z".repeat(43);
        let cookie = format!(
            "Set-Cookie: {COOKIE}{sid}; HttpOnly; SameSite=Strict; Path=/; Max-Age=43200\r\n"
        );
        let good = format!(
            "HTTP/1.1 200 OK\r\n{cookie}Content-Type: application/json\r\nContent-Length: 11\r\n\r\n{{\"ok\":true}}"
        );
        assert!(
            Route::Projects(&sid)
                .decode(good.as_bytes(), Unavailable)
                .is_ok()
        );
        for bad in [
            good.replace(&cookie, ""),
            good.replace(&cookie, &cookie.repeat(2)),
            good.replace("200 OK", "302 Found"),
            good.replace("11\r\n", "11\r\nContent-Length: 11\r\n"),
            good.replace("11\r\n", "11\r\nTransfer-Encoding: chunked\r\n"),
            good.replace("11\r\n", "10\r\n"),
            good.replace(&sid, &"x".repeat(43)),
            good.replace("Strict", "None"),
            good.replace("true", "null"),
        ] {
            assert!(
                Route::Projects(&sid)
                    .decode(bad.as_bytes(), Unavailable)
                    .is_err()
            );
        }
    }

    #[test]
    #[cfg(unix)]
    fn picker_rejects_alias_links_and_service_state() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let p = root.join("project");
        let state = root.join("state");
        fs::create_dir(&p).unwrap();
        fs::create_dir(&state).unwrap();
        let symlink = root.join("link");
        std::os::unix::fs::symlink(&p, &symlink).unwrap();
        assert_eq!(selected_folder(&p, &state).unwrap(), p.to_str().unwrap());
        for bad in [
            Path::new("/"),
            Path::new("relative"),
            &state,
            &root,
            &symlink,
        ] {
            assert_eq!(selected_folder(bad, &state), Err(Invalid));
        }
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "requires the exact Node runtime and source HTTP CLI"]
    fn project_changes_use_real_owned_dashboard_and_stop_at_stale_state() {
        use std::net::TcpListener;
        use std::os::unix::fs::PermissionsExt;
        let node = std::env::var_os("RELAI_TEST_NODE").unwrap();
        let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        let command = NodeServiceCommand::from_trusted_paths(
            node,
            repo.join("bin/rel-ai-mcp-http.js"),
            &repo,
        )
        .unwrap();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let state = root.join("state");
        let first = root.join("first");
        let second = root.join("second résumé");
        let third = root.join("third");
        for dir in [&first, &second, &third, &state] {
            fs::create_dir(dir).unwrap();
        }
        let config = state.join("config.json");
        fs::write(
            &config,
            serde_json::to_vec(&json!({"version":7,"stateDir":state,
            "deviceAccess":{"serial":{"enabled":true,"allowWrite":false,"approvedPorts":["fixture-port"]},
            "ssh":{"enabled":false,"allowInput":true,"approvedHosts":["first.invalid","second.invalid"],
            "executable":"/fixture/private/bin/ssh"}},
            "projectAccess":{"directFilesystem":false},"telemetry":{"diagnosticsEnabled":false,
            "usageReportingEnabled":false,"endpoint":""},"workspaces":{}}))
            .unwrap(),
        )
        .unwrap();
        let credentials = state.join(".env");
        let env = "REL_AI_MCP_TOKEN=dashboard-demo-test-token\n";
        fs::write(&credentials, env).unwrap();
        fs::set_permissions(&credentials, fs::Permissions::from_mode(0o600)).unwrap();
        // Seed only this fixture's disposable profile, before its owner
        // starts. The real HTTP handler must page and redact these records.
        let seed = std::process::Command::new(std::env::var_os("RELAI_TEST_NODE").unwrap())
            .env_clear()
            .current_dir(&repo)
            .env("REL_AI_MCP_CONFIG", &config)
            .env("REL_AI_MCP_STATE_DIR", &state)
            .env("HOME", &root)
            .args(["--input-type=module", "-e", r#"import { readConfig } from "./src/config.js";
import { recordTaskActivityEvent, flushTaskHistoryPersistence } from "./src/taskHistoryStore.ts";
const config=readConfig();
for (let n=0;n<51;n++){
   const id="work-"+String(n).padStart(2,"0");
   const ts=new Date(Date.UTC(2026,1,1,0,0,n)).toISOString();
   recordTaskActivityEvent(config,{task:{id,title:"Check "+n,status:"completed",
   createdAt:ts,startedAt:ts,updatedAt:ts,completedAt:ts,endedAt:ts,toolCallCount:n,
   summary:"token=secret-should-not-cross",objective:"hidden-objective",
   plan:{revision:1,steps:[{id:"test",title:"Checks",status:"completed",detail:"hidden-step-detail"}]}}});
}
await flushTaskHistoryPersistence(config);"#])
            .status()
            .unwrap();
        assert!(seed.success());
        let probe = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        let mut owner = ServiceSupervisor::start_with_options(
            command,
            &config,
            &state,
            ServiceLaunchOptions { port: Some(port) },
        )
        .unwrap();
        let read_config = || serde_json::from_slice::<Value>(&fs::read(&config).unwrap()).unwrap();
        let tools = owner.tool_catalog(&state).unwrap();
        let catalog = serde_json::to_value(&tools).unwrap();
        assert!(catalog.as_array().unwrap().iter().any(|tool| {
            tool["name"] == "relai_read" && tool["capabilities"] == json!(["inspect"])
        }));
        assert!(!catalog.to_string().contains("dashboard-demo-test-token"));
        let page = owner.task_history(&state, None).unwrap();
        let first_page = serde_json::to_value(&page).unwrap();
        assert_eq!(first_page["tasks"].as_array().unwrap().len(), 50);
        assert_eq!(first_page["tasks"][0]["steps"][0]["title"], "Checks");
        assert!(!first_page.to_string().contains("secret-should-not-cross"));
        assert!(!first_page.to_string().contains("hidden-"));
        let second_page = serde_json::to_value(
            owner
                .task_history(
                    &state,
                    serde_json::from_value(first_page["nextCursor"].clone()).unwrap(),
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(second_page["tasks"].as_array().unwrap().len(), 1);
        assert_eq!(second_page["nextCursor"], Value::Null);
        assert!(
            first_page["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v["id"] != second_page["tasks"][0]["id"])
        );
        let cancelled = owner.prepare_project(&state, create("alpha")).unwrap();
        assert!(cancelled.picker_title().is_some());
        assert_eq!(owner.save_project(&state, cancelled, None), Cancelled);
        assert_eq!(read_config()["workspaces"], json!({}));
        // Authenticated GET only. The saved list is not a port scan or a
        // count of live connections. Neither target strings nor paths cross IPC.
        let saved = fs::read(&config).unwrap();
        assert_eq!(
            serde_json::to_value(owner.device_policy(&state).unwrap()).unwrap(),
            json!({"serialEnabled":true,"allowWrite":false,"approvedPortCount":1,
                "sshEnabled":false,"allowInput":true,"approvedHostCount":2})
        );
        assert_eq!(fs::read(&config).unwrap(), saved);
        assert!(owner.browser_status(&state, "alpha").is_err());
        let action = owner.prepare_project(&state, create("alpha")).unwrap();
        let duplicate = owner.prepare_project(&state, create("alpha")).unwrap();
        assert_eq!(
            owner.save_project(&state, action, Some(first.clone())),
            Saved
        );
        assert_eq!(
            owner.save_project(&state, duplicate, Some(third.clone())),
            Conflict
        );
        assert_eq!(read_config()["workspaces"]["alpha"]["path"], json!(first));
        assert_eq!(
            serde_json::to_value(owner.browser_status(&state, "alpha").unwrap()).unwrap(),
            json!({"sessionCount":0,"tabCount":0,"handoffCount":0})
        );
        let stale = owner
            .prepare_project(&state, edit("alpha", "alpha", FolderChange::Only))
            .unwrap();
        let append = owner
            .prepare_project(&state, edit("alpha", "alpha", FolderChange::AddSource))
            .unwrap();
        assert_eq!(
            owner.save_project(&state, append, Some(second.clone())),
            Saved
        );
        assert_eq!(
            owner.save_project(&state, stale, Some(third.clone())),
            Conflict
        );
        assert_eq!(
            read_config()["workspaces"]["alpha"]["sourcePaths"],
            json!([first, second])
        );
        let replace = owner
            .prepare_project(&state, edit("alpha", "alpha", FolderChange::ReplacePrimary))
            .unwrap();
        assert_eq!(
            owner.save_project(&state, replace, Some(third.clone())),
            Saved
        );
        let rename = owner
            .prepare_project(&state, edit("alpha", "beta", FolderChange::Keep))
            .unwrap();
        assert!(rename.picker_title().is_none());
        assert_eq!(owner.save_project(&state, rename, None), Saved);
        assert!(read_config()["workspaces"].get("alpha").is_none());
        assert_eq!(
            read_config()["workspaces"]["beta"]["sourcePaths"],
            json!([third, second])
        );
        assert_eq!(owner.set_project_access(&state, true, false), Conflict);
        assert_eq!(owner.set_project_access(&state, false, true), Saved);
        assert_eq!(read_config()["projectAccess"]["directFilesystem"], true);
        assert_eq!(owner.set_project_access(&state, true, false), Saved);
        assert_eq!(read_config()["projectAccess"]["directFilesystem"], false);
        #[cfg(target_os = "linux")]
        control_fixture::exercise(&mut owner, &repo, &state, &credentials, env, port);
        #[cfg(target_os = "linux")]
        changes_fixture::exercise(&mut owner, &repo, &state, &third, port);
        diagnostics::exercise(&mut owner, &state, &config);
        assert_eq!(owner.tool_catalog(&state).unwrap(), tools);
        extensions::exercise(&mut owner, &state);
        let wrong_auth = owner.prepare_project(&state, create("gamma")).unwrap();
        let stopped = owner.prepare_project(&state, create("delta")).unwrap();
        fs::write(&credentials, "REL_AI_MCP_TOKEN=wrong\n").unwrap();
        assert_eq!(
            owner.set_diagnostic_telemetry(&state, false, true),
            Unavailable
        );
        assert_eq!(read_config()["telemetry"]["diagnosticsEnabled"], false);
        assert!(matches!(owner.device_policy(&state), Err(Unavailable)));
        assert!(matches!(owner.tool_catalog(&state), Err(Unavailable)));
        assert!(owner.browser_status(&state, "beta").is_err());
        assert!(matches!(owner.task_history(&state, None), Err(Unavailable)));
        assert!(matches!(owner.recent_activity(&state), Err(Unavailable)));
        assert_eq!(
            owner.save_project(&state, wrong_auth, Some(first.clone())),
            Unavailable
        );
        assert!(matches!(
            owner.prepare_project(&state, create("gamma")),
            Err(Unavailable)
        ));
        assert_eq!(owner.installed_extensions(&state), Err(Unavailable));
        fs::write(&credentials, env).unwrap();
        assert!(owner.stop().clean);
        assert_eq!(owner.installed_extensions(&state), Err(Unavailable));
        assert_eq!(
            owner.set_diagnostic_telemetry(&state, false, true),
            Unavailable
        );
        assert_eq!(read_config()["telemetry"]["diagnosticsEnabled"], false);
        assert!(matches!(owner.device_policy(&state), Err(Unavailable)));
        assert!(matches!(owner.tool_catalog(&state), Err(Unavailable)));
        assert!(owner.browser_status(&state, "beta").is_err());
        assert!(matches!(owner.task_history(&state, None), Err(Unavailable)));
        assert!(matches!(owner.recent_activity(&state), Err(Unavailable)));
        assert_eq!(
            owner.save_project(&state, stopped, Some(first)),
            Unavailable
        );
        assert_eq!(read_config()["workspaces"].as_object().unwrap().len(), 1);
        assert!(TcpListener::bind(("127.0.0.1", port)).is_ok());
    }
}
