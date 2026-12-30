//! Owner-side lifecycle for the existing JavaScript HTTP service.
//!
//! This module does not implement another transport. A trusted desktop resolver
//! injects the already-packaged Node executable, the existing
//! `bin/rel-ai-mcp-http.js` entry point, and their working directory. The
//! supervisor preserves the service's existing readiness line, authenticates
//! readiness with the existing loopback `/health` endpoint, and uses a private
//! parent-control stdin command for graceful stop. No token is copied to argv
//! or returned to a renderer.

#[cfg(feature = "desktop-dashboard")]
mod dashboard;
#[cfg(feature = "desktop-dashboard")]
pub use dashboard::{CatalogTool, InstalledExtension, MonthlyAnalytics};
#[cfg(feature = "desktop-dashboard")]
pub use dashboard::{
    BrowserStatus, DashboardSave, DevicePolicy, PreparedProject, PreparedTaskControl,
    ProjectChange, RecentActivity, RunningCommands, TaskChanges, TaskChangesRequest, TaskControl,
    TaskControlResult, TaskCursor, TaskPage,
};

use serde::Deserialize;
use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const READY_TIMEOUT: Duration = Duration::from_secs(60);
const HEALTH_TIMEOUT: Duration = Duration::from_secs(3);
const STOP_TIMEOUT: Duration = Duration::from_secs(12);
const STDERR_STOP_TIMEOUT: Duration = Duration::from_millis(500);
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const HEALTH_POLL_INTERVAL: Duration = Duration::from_millis(25);
const READY_PREFIX: &str = "HTTP server listening on http://";
const LOOPBACK_HOST: &str = "127.0.0.1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceState {
    Starting,
    Running,
    Stopped,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceStatus {
    pub state: ServiceState,
    pub port: Option<u16>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceStopResult {
    pub clean: bool,
    pub forced: bool,
    pub orphaned: bool,
    pub exit_code: Option<i32>,
    pub signaled: bool,
}

impl ServiceStopResult {
    fn from_exit(status: Option<ExitStatus>, forced: bool, orphaned: bool) -> Self {
        let exit_code = status.and_then(|status| status.code());
        let signaled = status.is_some_and(|status| status.code().is_none());
        let clean = !forced && !orphaned && status.is_some_and(|status| status.success());
        Self {
            clean,
            forced,
            orphaned,
            exit_code,
            signaled,
        }
    }
}

/// Result of an explicit idle drain of the currently held Windows child.
/// Drained is service-local evidence, never authority to launch a desktop.
#[cfg(all(windows, feature = "desktop-computer-observe"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceIdleDrain {
    Busy,
    Drained,
    Unavailable,
}

/// Non-secret launch values supplied by the native owner. The host is always
/// fixed to loopback; only the existing CLI port option is injectable.
#[derive(Debug, Clone, Default)]
pub struct ServiceLaunchOptions {
    pub port: Option<u16>,
}

/// An injected package-owned command. There is intentionally no PATH lookup:
/// the Tauri owner receives these paths from the fixed package resolver.
#[derive(Debug, Clone)]
pub struct NodeServiceCommand {
    executable: PathBuf,
    entry: PathBuf,
    cwd: PathBuf,
    #[cfg(target_os = "macos")]
    mac_profile: Option<MacServiceProfile>,
}

// Keep the owner's control profile separate from the service's data store.
// A user can explicitly select the default profile path, so comparing paths
// alone cannot tell us whether to override the configured data store.
#[cfg(any(target_os = "macos", all(test, target_os = "linux")))]
#[derive(Debug, Clone)]
struct MacServiceProfile {
    home: PathBuf,
    explicit: Option<PathBuf>,
}

#[cfg(any(target_os = "macos", all(test, target_os = "linux")))]
impl MacServiceProfile {
    fn capture(source: &relai_config_domain::ConfigLocation) -> Self {
        Self {
            home: source.home().to_path_buf(),
            explicit: source
                .state_override()
                .map(|path| relai_config_domain::lexical_absolute(&source.cwd().join(path))),
        }
    }

    fn bind(&self, launch: &mut Command, state_dir: &Path) -> Result<(), String> {
        let controls = self
            .explicit
            .clone()
            .unwrap_or_else(|| self.home.join(".rel-ai-mcp"));
        if !self.home.is_absolute() || controls != state_dir {
            return Err("HTTP service profile selection changed".into());
        }
        launch.env("HOME", &self.home);
        if let Some(selected) = &self.explicit {
            launch.env("REL_AI_MCP_STATE_DIR", selected);
        } else {
            // With no override, Node still reads .env and connection.json
            // under the captured HOME, but honors config.stateDir for data.
            launch.env_remove("REL_AI_MCP_STATE_DIR");
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
pub struct LocalSetupFileIdentity {
    pub device: String,
    pub inode: String,
}

#[derive(Debug, Deserialize)]
pub struct LocalSetupReceipt {
    pub ok: bool,
    pub files: LocalSetupFiles,
}

#[derive(Debug, Deserialize)]
pub struct LocalSetupFiles {
    pub config: LocalSetupFileIdentity,
    pub credentials: LocalSetupFileIdentity,
}

impl NodeServiceCommand {
    pub fn from_trusted_paths(
        executable: impl Into<PathBuf>,
        entry: impl Into<PathBuf>,
        cwd: impl Into<PathBuf>,
    ) -> Result<Self, String> {
        let executable = trusted_file(executable.into(), true, "Node runtime")?;
        let entry = trusted_file(entry.into(), false, "HTTP service entry")?;
        let cwd = trusted_directory(cwd.into(), "HTTP service directory")?;
        Ok(Self {
            executable,
            entry,
            cwd,
            #[cfg(target_os = "macos")]
            mac_profile: None,
        })
    }

    #[cfg(target_os = "macos")]
    pub fn with_macos_profile(mut self, owner: &relai_config_domain::ConfigLocation) -> Self {
        self.mac_profile = Some(MacServiceProfile::capture(owner));
        self
    }

    #[cfg(test)]
    fn command_line(&self) -> (&Path, &Path, &Path) {
        (&self.executable, &self.entry, &self.cwd)
    }

    /// Ask the already-packaged service entry point to perform its one-shot
    /// first-run local bootstrap. This is deliberately not a generic child
    /// process API: the fixed entry point receives one fixed operation and the
    /// owner-controlled absolute config/state paths only through environment.
    /// No token, host, port, URL, or renderer value is placed on argv.
    pub fn initialize_local(
        &self,
        config_path: &Path,
        state_dir: &Path,
    ) -> Result<LocalSetupReceipt, String> {
        if !config_path.is_absolute() || !state_dir.is_absolute() {
            return Err("HTTP service configuration and state paths must be absolute".into());
        }
        let output = Command::new(&self.executable)
            .arg(&self.entry)
            .arg("--initialize-local")
            .current_dir(&self.cwd)
            .env_clear()
            .envs(allowlisted_environment())
            .env("REL_AI_MCP_CONFIG", config_path)
            .env("REL_AI_MCP_STATE_DIR", state_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .map_err(|_| "HTTP service local setup could not start".to_owned())?;
        if !output.status.success() || output.stdout.len() > 4096 {
            return Err("HTTP service local setup was not completed".into());
        }
        let receipt: LocalSetupReceipt = serde_json::from_slice(&output.stdout)
            .map_err(|_| "HTTP service local setup receipt was invalid".to_owned())?;
        if !receipt.ok {
            return Err("HTTP service local setup was not completed".into());
        }
        Ok(receipt)
    }
}

pub struct ServiceSupervisor {
    status: Arc<Mutex<ServiceStatus>>,
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    stderr_reader: Option<JoinHandle<bool>>,
    last_stop: Option<ServiceStopResult>,
    #[cfg(all(windows, feature = "desktop-computer-observe"))]
    effect_pipe: Option<crate::desktop_effect_pipe::ChildEffectPipe>,
}

impl ServiceSupervisor {
    pub fn start(
        command: NodeServiceCommand,
        config_path: &Path,
        state_dir: &Path,
    ) -> Result<Self, String> {
        Self::start_with_options(
            command,
            config_path,
            state_dir,
            ServiceLaunchOptions::default(),
        )
    }

    /// Start the existing service with owner-supplied non-secret CLI values.
    /// The Node CLI remains the owner of HTTP/auth behavior.
    pub fn start_with_options(
        command: NodeServiceCommand,
        config_path: &Path,
        state_dir: &Path,
        options: ServiceLaunchOptions,
    ) -> Result<Self, String> {
        if !config_path.is_absolute() || !state_dir.is_absolute() {
            return Err("HTTP service configuration and state paths must be absolute".into());
        }
        #[cfg(all(windows, feature = "desktop-computer-observe"))]
        let effect_pipe = {
            let source = relai_config_domain::ConfigLocation::from_parts(
                std::env::home_dir().ok_or("Native desktop profile home is unavailable")?,
                std::env::current_dir().map_err(|_| "Native desktop profile working directory is unavailable")?,
                Some(config_path.as_os_str().to_owned()),
                Some(state_dir.as_os_str().to_owned()),
            ).map_err(|_| "Native desktop profile is unavailable")?;
            crate::desktop_effect_pipe::ChildEffectPipe::start(source)?
        };
        let token = read_saved_auth(state_dir)?;
        let status = Arc::new(Mutex::new(ServiceStatus {
            state: ServiceState::Starting,
            port: None,
        }));
        let (ready_tx, ready_rx) = mpsc::channel();
        let mut launch = Command::new(&command.executable);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            launch.creation_flags(CREATE_NO_WINDOW);
        }
        launch.arg(&command.entry).args(["--host", LOOPBACK_HOST]);
        if let Some(port) = options.port {
            launch.args(["--port", &port.to_string()]);
        }
        // Observation only: it cannot select an owner or change the public
        // protocol. Never forward an arbitrary environment value or log.
        let deb_desktop = cfg!(target_os = "linux")
            && command.entry
                == Path::new("/usr/libexec/rel-ai-mcp-launcher/resources/bin/rel-ai-mcp-http.js");
        let observe_read = deb_desktop && std::env::var(DISPATCH_FLAG).as_deref() == Ok("1");
        launch
            .arg("--no-profile-write")
            .current_dir(&command.cwd)
            .env_clear()
            .envs(allowlisted_environment())
            // These select the real desktop's system URI association backend.
            // No locale handler, command or arbitrary env is request-derived.
            .envs(["XDG_CURRENT_DESKTOP", "DESKTOP_SESSION"].into_iter().filter_map(|key| {
                deb_desktop.then(|| std::env::var_os(key)).flatten().map(|value| (key, value))
            }))
            .envs(observe_read.then_some((DISPATCH_FLAG, "1")))
            // Credentials remain in the owner-controlled state file; neither
            // token nor auth-bypass state is ever placed on argv.
            .env("REL_AI_MCP_CONFIG", config_path)
            .env("REL_AI_MCP_STATE_DIR", state_dir);
        #[cfg(all(windows, feature = "desktop-computer-observe"))]
        launch.env("REL_AI_MCP_NATIVE_DESKTOP_PIPE", effect_pipe.name());
        #[cfg(target_os = "macos")]
        if let Some(profile) = &command.mac_profile {
            profile.bind(&mut launch, state_dir)?;
        }
        let mut child = launch
            .env("REL_AI_MCP_PARENT_CONTROL", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| "HTTP service could not start".to_owned())?;
        #[cfg(all(windows, feature = "desktop-computer-observe"))]
        effect_pipe.bind_child(child.id());
        let stderr = match child.stderr.take() {
            Some(stderr) => stderr,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("HTTP service stderr is unavailable".to_owned());
            }
        };
        let stderr_reader = thread::Builder::new()
            .name("relai-http-service-log".into())
            .spawn(move || read_ready_receipt(stderr, ready_tx, observe_read.then(io::stderr)))
            .map_err(|_| {
                let _ = child.kill();
                let _ = child.wait();
                "HTTP service readiness monitor could not start".to_owned()
            })?;
        let deadline = Instant::now() + READY_TIMEOUT;
        let port = loop {
            if Instant::now() >= deadline {
                let stdin = child.stdin.take();
                let mut supervisor = Self {
                    status,
                    child: Some(child),
                    stdin,
                    stderr_reader: Some(stderr_reader),
                    last_stop: None,
                    #[cfg(all(windows, feature = "desktop-computer-observe"))]
                    effect_pipe: Some(effect_pipe),
                };
                let _ = supervisor.stop();
                return Err("HTTP service did not become ready".into());
            }
            match ready_rx.recv_timeout(POLL_INTERVAL) {
                Ok(Some(port)) => break port,
                Ok(None) | Err(RecvTimeoutError::Timeout) => {
                    if child.try_wait().ok().flatten().is_some() {
                        let stdin = child.stdin.take();
                        let mut supervisor = Self {
                            status: Arc::clone(&status),
                            child: Some(child),
                            stdin,
                            stderr_reader: Some(stderr_reader),
                            last_stop: None,
                            #[cfg(all(windows, feature = "desktop-computer-observe"))]
                            effect_pipe: Some(effect_pipe),
                        };
                        let _ = supervisor.stop();
                        return Err("HTTP service exited before becoming ready".into());
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    let stdin = child.stdin.take();
                    let mut supervisor = Self {
                        status: Arc::clone(&status),
                        child: Some(child),
                        stdin,
                        stderr_reader: Some(stderr_reader),
                        last_stop: None,
                        #[cfg(all(windows, feature = "desktop-computer-observe"))]
                        effect_pipe: Some(effect_pipe),
                    };
                    let _ = supervisor.stop();
                    return Err("HTTP service readiness monitor stopped".into());
                }
            }
        };
        // A readiness line alone is not proof that this child owns a healthy
        // listener. Probe the existing authenticated service's public health
        // endpoint on loopback before exposing Running to the desktop owner.
        if let Err((_probe, _outcome)) = health_check(port, &token) {
            let stdin = child.stdin.take();
            let mut supervisor = Self {
                status: Arc::clone(&status),
                child: Some(child),
                stdin,
                stderr_reader: Some(stderr_reader),
                last_stop: None,
                #[cfg(all(windows, feature = "desktop-computer-observe"))]
                effect_pipe: Some(effect_pipe),
            };
            let _ = supervisor.stop();
            #[cfg(target_os = "macos")]
            let _ = writeln!(
                io::stderr().lock(),
                "RELAI_MACOS_SERVICE_OWNER_HEALTH_PROBE={} last-outcome={}",
                _probe.label(),
                _outcome.label()
            );
            return Err("HTTP service health check failed".into());
        }
        let stdin = child.stdin.take();
        if let Ok(mut current) = status.lock() {
            current.state = ServiceState::Running;
            current.port = Some(port);
        }
        Ok(Self {
            status,
            child: Some(child),
            stdin,
            stderr_reader: Some(stderr_reader),
            last_stop: None,
            #[cfg(all(windows, feature = "desktop-computer-observe"))]
            effect_pipe: Some(effect_pipe),
        })
    }

    pub fn status(&mut self) -> ServiceStatus {
        // A child that exits outside the owner's normal stop path must not
        // leave a stale Running receipt in the dashboard. `try_wait` is
        // non-blocking and also reaps an observed exit; failures fail closed.
        let child_unavailable = match self.child.as_mut() {
            Some(child) => match child.try_wait() {
                Ok(None) => false,
                Ok(Some(_)) | Err(_) => true,
            },
            None => false,
        };
        if child_unavailable {
            #[cfg(all(windows, feature = "desktop-computer-observe"))]
            if let Some(pipe) = self.effect_pipe.as_ref() {
                pipe.begin_stop();
            }
            if let Ok(mut current) = self.status.lock() {
                current.state = ServiceState::Unavailable;
                current.port = None;
            }
        }
        self.status
            .lock()
            .map(|status| *status)
            .unwrap_or(ServiceStatus {
                state: ServiceState::Unavailable,
                port: None,
            })
    }

    /// Ask the existing CLI to perform normal shutdown cleanup. Forced or
    /// orphaned termination is surfaced as unavailable rather than reported as
    /// a clean stop.
    pub fn stop(&mut self) -> ServiceStopResult {
        if self.child.is_none() {
            return self
                .last_stop
                .unwrap_or_else(|| ServiceStopResult::from_exit(None, false, true));
        }
        #[cfg(all(windows, feature = "desktop-computer-observe"))]
        if let Some(pipe) = self.effect_pipe.as_ref() {
            pipe.begin_stop();
        }
        // A zero exit can predate our stop, or follow an unrelated EOF.
        // Reap and join even on failure, but never use either as evidence
        // that this supervisor issued a shutdown to its live generation.
        let live = self.status().state == ServiceState::Running;
        let requested = self.stdin.take().is_some_and(|mut stdin| {
            stdin
                .write_all(b"shutdown\n")
                .and_then(|_| stdin.flush())
                .is_ok()
        });
        self.finish_stop(live && requested)
    }

    /// The trusted desktop must have its own approved close intent before
    /// calling this. A stale/unknown outcome never permits another attempt.
    #[cfg(all(windows, feature = "desktop-computer-observe"))]
    pub fn drain_idle(&mut self, state_dir: &Path) -> ServiceIdleDrain {
        use crate::desktop_effect_pipe::IdleDrainReply;
        let current = self.status();
        let Some(port) = current.port.filter(|_| current.state == ServiceState::Running) else {
            return ServiceIdleDrain::Unavailable;
        };
        // The saved credential selected by the same owner must still be
        // accepted by this live child. Never restart across a changed bearer.
        let Ok(token) = read_saved_auth(state_dir) else {
            return ServiceIdleDrain::Unavailable;
        };
        if health_check(port, &token).is_err() || self.status() != current {
            return ServiceIdleDrain::Unavailable;
        }
        let reply = match (&self.effect_pipe, &mut self.stdin) {
            (Some(pipe), Some(input)) => pipe.request_idle_drain(input, STOP_TIMEOUT),
            _ => None,
        };
        match reply {
            Some(IdleDrainReply::Busy) if self.status().state == ServiceState::Running => {
                ServiceIdleDrain::Busy
            }
            Some(IdleDrainReply::Drained) => {
                // The typed result came from the original process over its
                // PID-bound pipe, not its logs or numeric exit. Close stdin
                // and require the same child's clean exit and final drains.
                if let Some(pipe) = &self.effect_pipe {
                    pipe.begin_stop();
                }
                drop(self.stdin.take());
                if self.finish_stop(true).clean {
                    ServiceIdleDrain::Drained
                } else {
                    ServiceIdleDrain::Unavailable
                }
            }
            _ => {
                // Do not send a second command, claim stopped, or kill a
                // possibly-busy predecessor just because a receipt was lost.
                if let Ok(mut current) = self.status.lock() {
                    current.state = ServiceState::Unavailable;
                    current.port = None;
                }
                ServiceIdleDrain::Unavailable
            }
        }
    }

    fn finish_stop(&mut self, confirmed: bool) -> ServiceStopResult {
        let mut forced = false;
        let mut orphaned = false;
        let mut exit_status = None;
        if let Some(mut child) = self.child.take() {
            let deadline = Instant::now() + STOP_TIMEOUT;
            loop {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        exit_status = Some(status);
                        break;
                    }
                    Ok(None) if Instant::now() < deadline => thread::sleep(POLL_INTERVAL),
                    _ => {
                        forced = true;
                        let _ = child.kill();
                        match child.wait() {
                            Ok(status) => exit_status = Some(status),
                            Err(_) => orphaned = true,
                        }
                        break;
                    }
                }
            }
        }
        let stderr_complete = self.join_stderr_reader();
        if stderr_complete.is_none() {
            orphaned = true;
        }
        #[cfg(all(windows, feature = "desktop-computer-observe"))]
        if self.effect_pipe.take().is_some_and(|mut pipe| !pipe.stop()) {
            orphaned = true;
        }
        let mut result = ServiceStopResult::from_exit(exit_status, forced, orphaned);
        result.clean &= confirmed && stderr_complete == Some(true);
        if let Ok(mut current) = self.status.lock() {
            current.state = if result.clean {
                ServiceState::Stopped
            } else {
                ServiceState::Unavailable
            };
            current.port = None;
        } else {
            result.clean = false;
        }
        self.last_stop = Some(result);
        result
    }

    // None: a descendant may still hold the pipe. Some(false): the reader
    // has terminated, but panicked or failed before observing EOF.
    fn join_stderr_reader(&mut self) -> Option<bool> {
        let reader = self.stderr_reader.take()?;
        let deadline = Instant::now() + STDERR_STOP_TIMEOUT;
        while !reader.is_finished() && Instant::now() < deadline {
            thread::sleep(POLL_INTERVAL);
        }
        if reader.is_finished() {
            Some(reader.join().unwrap_or(false))
        } else {
            // A descendant can inherit stderr after the owned child exits. Do
            // not wait forever for that unrelated stream; report unclean.
            None
        }
    }
}

impl Drop for ServiceSupervisor {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

const DISPATCH_FLAG: &str = "REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH";
const DISPATCH_LINE: &[u8] = b"REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH=";
const OBSERVED_READ: &str = "RELAI_DEB_READ_DISPATCH=";
const OBSERVED_EXEC: &str = "RELAI_DEB_EXEC_DISPATCH=";
const OBSERVED_HISTORY: &str = "RELAI_DEB_HISTORY_DISPATCH=";
const OBSERVED_GOAL_STATUS: &str = "RELAI_DEB_GOAL_STATUS_DISPATCH=";
const OBSERVED_GOAL_PAUSE: &str = "RELAI_DEB_GOAL_PAUSE_DISPATCH=";
const OBSERVED_GOAL_STOP: &str = "RELAI_DEB_GOAL_STOP_DISPATCH=";
const OBSERVED_GOAL_RESUME: &str = "RELAI_DEB_GOAL_RESUME_DISPATCH=";
const OBSERVED_GOAL_UPDATE: &str = "RELAI_DEB_GOAL_UPDATE_DISPATCH=";
const OBSERVED_RESULT: &str = "RELAI_DEB_RESULT_DISPATCH=";
const OBSERVED_STATUS: &str = "RELAI_DEB_STATUS_DISPATCH=";
const OBSERVED_BEGIN: &str = "RELAI_DEB_BEGIN_DISPATCH=";
const OBSERVED_PLAN: &str = "RELAI_DEB_PLAN_DISPATCH=";
const OBSERVED_CONTEXT: &str = "RELAI_DEB_CONTEXT_DISPATCH=";
const OBSERVED_WORK_STOP: &str = "RELAI_DEB_WORK_STOP_DISPATCH=";
const OBSERVED_WORK_CANCEL: &str = "RELAI_DEB_WORK_CANCEL_DISPATCH=";
const OBSERVED_WORK_FINISH: &str = "RELAI_DEB_WORK_FINISH_DISPATCH=";
const OBSERVED_WORK_COMPLETE: &str = "RELAI_DEB_WORK_COMPLETE_DISPATCH=";
const OBSERVED_SEARCH: &str = "RELAI_DEB_SEARCH_DISPATCH=";
const OBSERVED_SNAPSHOT: &str = "RELAI_DEB_SNAPSHOT_DISPATCH=";
const OBSERVED_PROCESS_LIST: &str = "RELAI_DEB_PROCESS_LIST_DISPATCH=";
const OBSERVED_PROCESS_READ: &str = "RELAI_DEB_PROCESS_READ_DISPATCH=";
const OBSERVED_PROCESS_WRITE: &str = "RELAI_DEB_PROCESS_WRITE_DISPATCH=";
const OBSERVED_PROCESS_START: &str = "RELAI_DEB_PROCESS_START_DISPATCH=";
const OBSERVED_PROCESS_STOP: &str = "RELAI_DEB_PROCESS_STOP_DISPATCH=";
const OBSERVED_COMMIT: &str = "RELAI_DEB_COMMIT_DISPATCH=";
const OBSERVED_PUSH: &str = "RELAI_DEB_PUSH_DISPATCH=";
const OBSERVED_DRAFT_PR: &str = "RELAI_DEB_DRAFT_PR_DISPATCH=";
const OBSERVED_DIFF: &str = "RELAI_DEB_DIFF_DISPATCH=";
const OBSERVED_TIDY_PLAN: &str = "RELAI_DEB_TIDY_PLAN_DISPATCH=";
const OBSERVED_TIDY_RUN: &str = "RELAI_DEB_TIDY_RUN_DISPATCH=";
const OBSERVED_EDIT: &str = "RELAI_DEB_EDIT_DISPATCH=";
const OBSERVED_RESTORE: &str = "RELAI_DEB_RESTORE_DISPATCH=";
const OBSERVED_CHECKPOINT: &str = "RELAI_DEB_CHECKPOINT_DISPATCH=";
const OBSERVED_REPLAY: &str = "RELAI_DEB_REPLAY_DISPATCH=";
const OBSERVED_VALIDATE_HTTP: &str = "RELAI_DEB_VALIDATE_HTTP_DISPATCH=";
const OBSERVED_UI_STOP: &str = "RELAI_DEB_UI_STOP_DISPATCH=";
const OBSERVED_UI_SNAPSHOT: &str = "RELAI_DEB_UI_SNAPSHOT_DISPATCH=";
const OBSERVED_UI_SCREENSHOT: &str = "RELAI_DEB_UI_SCREENSHOT_DISPATCH=";
const OBSERVED_UI_RELOAD: &str = "RELAI_DEB_UI_RELOAD_DISPATCH=";
const OBSERVED_UI_START: &str = "RELAI_DEB_UI_START_DISPATCH=";
const OBSERVED_UI_INTERACT: &str = "RELAI_DEB_UI_INTERACT_DISPATCH=";
const OBSERVED_UI_NAVIGATE: &str = "RELAI_DEB_UI_NAVIGATE_DISPATCH=";
const OBSERVED_UI_CONSOLE: &str = "RELAI_DEB_UI_CONSOLE_DISPATCH=";
const OBSERVED_UI_NETWORK: &str = "RELAI_DEB_UI_NETWORK_DISPATCH=";
const OBSERVED_UI_VIEWPORT: &str = "RELAI_DEB_UI_VIEWPORT_DISPATCH=";
const OBSERVED_BROWSER_HANDOFF: &str = "RELAI_DEB_BROWSER_HANDOFF_DISPATCH=";
const OBSERVED_BROWSER_START: &str = "RELAI_DEB_BROWSER_START_DISPATCH=";
const OBSERVED_BROWSER_DOWNLOAD: &str = "RELAI_DEB_BROWSER_DOWNLOAD_DISPATCH=";
const OBSERVED_BROWSER_UPLOAD: &str = "RELAI_DEB_BROWSER_UPLOAD_DISPATCH=";
const OBSERVED_BROWSER_SCREENSHOT: &str = "RELAI_DEB_BROWSER_SCREENSHOT_DISPATCH=";
const OBSERVED_BROWSER_INTERACT: &str = "RELAI_DEB_BROWSER_INTERACT_DISPATCH=";
const OBSERVED_BROWSER_STATUS: &str = "RELAI_DEB_BROWSER_STATUS_DISPATCH=";
const OBSERVED_BROWSER_SNAPSHOT: &str = "RELAI_DEB_BROWSER_SNAPSHOT_DISPATCH=";
const OBSERVED_BROWSER_TABS: &str = "RELAI_DEB_BROWSER_TABS_DISPATCH=";
const OBSERVED_BROWSER_OPEN_TAB: &str = "RELAI_DEB_BROWSER_OPEN_TAB_DISPATCH=";
const OBSERVED_BROWSER_STOP: &str = "RELAI_DEB_BROWSER_STOP_DISPATCH=";
const OBSERVED_BROWSER_CLOSE_TAB: &str = "RELAI_DEB_BROWSER_CLOSE_TAB_DISPATCH=";
const OBSERVED_BROWSER_NAVIGATE: &str = "RELAI_DEB_BROWSER_NAVIGATE_DISPATCH=";
const OBSERVED_BROWSER_RESUME: &str = "RELAI_DEB_BROWSER_RESUME_DISPATCH=";
const OBSERVED_COMPUTER_STATUS: &str = "RELAI_DEB_COMPUTER_STATUS_DISPATCH=";
const OBSERVED_COMPUTER_BATCH: &str = "RELAI_DEB_COMPUTER_BATCH_DISPATCH=";
const OBSERVED_DESKTOP_APPLICATION: &str = "RELAI_DEB_DESKTOP_APPLICATION_DISPATCH=";
const OBSERVED_DESKTOP_OPEN_PATH: &str = "RELAI_DEB_DESKTOP_OPEN_PATH_DISPATCH=";
const OBSERVED_DESKTOP_REVEAL: &str = "RELAI_DEB_DESKTOP_REVEAL_DISPATCH=";
const OBSERVED_DESKTOP_OPEN_URI: &str = "RELAI_DEB_DESKTOP_OPEN_URI_DISPATCH=";
const OBSERVED_COMPUTER_DISPLAYS: &str = "RELAI_DEB_COMPUTER_DISPLAYS_DISPATCH=";
const OBSERVED_COMPUTER_STOP: &str = "RELAI_DEB_COMPUTER_STOP_DISPATCH=";
const OBSERVED_COMPUTER_APPROVE: &str = "RELAI_DEB_COMPUTER_APPROVE_APP_DISPATCH=";
const OBSERVED_COMPUTER_REVOKE: &str = "RELAI_DEB_COMPUTER_REVOKE_APP_DISPATCH=";
const OBSERVED_INSPECT_SYMBOL: &str = "RELAI_DEB_INSPECT_SYMBOL_DISPATCH=";
const OBSERVED_INSPECT_TRACE: &str = "RELAI_DEB_INSPECT_TRACE_DISPATCH=";
const OBSERVED_INSPECT_RELATED: &str = "RELAI_DEB_INSPECT_RELATED_DISPATCH=";
const OBSERVED_INSPECT_ARCHITECTURE: &str = "RELAI_DEB_INSPECT_ARCHITECTURE_DISPATCH=";
const OBSERVED_SEARCH_SEMANTIC: &str = "RELAI_DEB_SEARCH_SEMANTIC_DISPATCH=";
const OBSERVED_COMPOSE: &str = "RELAI_DEB_COMPOSE_DISPATCH=";
const OBSERVED_INSPECT_AUDIT: &str = "RELAI_DEB_INSPECT_AUDIT_DISPATCH=";
const OBSERVED_INSPECT_DEFINITION: &str = "RELAI_DEB_INSPECT_DEFINITION_DISPATCH=";
const OBSERVED_INSPECT_IMPACT: &str = "RELAI_DEB_INSPECT_IMPACT_DISPATCH=";
const OBSERVED_INSPECT_IMPLEMENTATION: &str = "RELAI_DEB_INSPECT_IMPLEMENTATION_DISPATCH=";
const OBSERVED_INSPECT_HOVER: &str = "RELAI_DEB_INSPECT_HOVER_DISPATCH=";
const OBSERVED_INSPECT_REFERENCES: &str = "RELAI_DEB_INSPECT_REFERENCES_DISPATCH=";
const OBSERVED_INSPECT_DIAGNOSTICS: &str = "RELAI_DEB_INSPECT_DIAGNOSTICS_DISPATCH=";
const OBSERVED_CHECKS: &str = "RELAI_DEB_CHECKS_DISPATCH=";
const OBSERVED_DIAGNOSTICS: &str = "RELAI_DEB_DIAGNOSTICS_DISPATCH=";

// Exactly the existing host's successful installed action receipt plus the
// direct child PID. Never forward arbitrary child stderr, even on parse errors.
fn deb_action_observation(frame: &[u8]) -> Option<String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Trace<'a> {
        child_pid: i32,
        #[serde(borrow)]
        production_dispatch: Dispatch<'a>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Dispatch<'a> {
        entrypoint: &'a str,
        handler: &'a str,
        implementation_crate: &'a str,
        used_legacy_fallback: bool,
        routed_binding: &'a str,
        transport: &'a str,
        method: &'a str,
        correlation: &'a str,
    }
    if frame.len() > 512 {
        return None;
    }
    let trace: Trace<'_> = serde_json::from_slice(frame.strip_suffix(b"\n")?).ok()?;
    let d = trace.production_dispatch;
    if trace.child_pid <= 0
        || d.entrypoint != "installed-production-default"
        || d.handler != "rust"
        || d.implementation_crate != "relai-mcp"
        || d.used_legacy_fallback
        || d.transport != "streamable-http"
        || !crate::installed_action_protocol::uuid(d.correlation)
        || d.correlation.as_bytes()[14] != b'4'
        || !matches!(d.correlation.as_bytes()[19], b'8' | b'9' | b'a' | b'b')
    {
        return None;
    }
    let marker = match (d.routed_binding, d.method) {
        ("relai_read:default", "tools/call" | "resources/read") => OBSERVED_READ,
        ("relai_exec:default", "tools/call") => OBSERVED_EXEC,
        ("relai_work:history", "tools/call") => OBSERVED_HISTORY,
        ("relai_work:goal_status", "tools/call") => OBSERVED_GOAL_STATUS,
        ("relai_work:goal_pause", "tools/call") => OBSERVED_GOAL_PAUSE,
        ("relai_work:goal_stop", "tools/call") => OBSERVED_GOAL_STOP,
        ("relai_work:goal_resume", "tools/call") => OBSERVED_GOAL_RESUME,
        ("relai_work:goal_update", "tools/call") => OBSERVED_GOAL_UPDATE,
        ("relai_work:result", "tools/call") => OBSERVED_RESULT,
        ("relai_work:status", "tools/call") => OBSERVED_STATUS,
        ("relai_work:begin", "tools/call") => OBSERVED_BEGIN,
        ("relai_work:plan", "tools/call") => OBSERVED_PLAN,
        ("relai_work:context", "tools/call") => OBSERVED_CONTEXT,
        ("relai_work:stop", "tools/call") => OBSERVED_WORK_STOP,
        ("relai_work:cancel", "tools/call") => OBSERVED_WORK_CANCEL,
        ("relai_work:finish", "tools/call") => OBSERVED_WORK_FINISH,
        ("relai_work:complete", "tools/call") => OBSERVED_WORK_COMPLETE,
        ("relai_search:text", "tools/call") => OBSERVED_SEARCH,
        ("relai_snapshot:default", "tools/call") => OBSERVED_SNAPSHOT,
        ("relai_process:list", "tools/call") => OBSERVED_PROCESS_LIST,
        ("relai_process:read", "tools/call") => OBSERVED_PROCESS_READ,
        ("relai_process:write", "tools/call") => OBSERVED_PROCESS_WRITE,
        ("relai_process:start", "tools/call") => OBSERVED_PROCESS_START,
        ("relai_process:stop", "tools/call") => OBSERVED_PROCESS_STOP,
        ("relai_publish:commit", "tools/call") => OBSERVED_COMMIT,
        ("relai_publish:push", "tools/call") => OBSERVED_PUSH,
        ("relai_publish:draft_pr", "tools/call") => OBSERVED_DRAFT_PR,
        ("relai_changes:diff", "tools/call") => OBSERVED_DIFF,
        ("relai_changes:tidy_plan", "tools/call") => OBSERVED_TIDY_PLAN,
        ("relai_changes:tidy_run", "tools/call") => OBSERVED_TIDY_RUN,
        ("relai_edit:default", "tools/call") => OBSERVED_EDIT,
        ("relai_changes:restore", "tools/call") => OBSERVED_RESTORE,
        ("relai_changes:checkpoint", "tools/call") => OBSERVED_CHECKPOINT,
        ("relai_changes:replay", "tools/call") => OBSERVED_REPLAY,
        ("relai_validate:http", "tools/call") => OBSERVED_VALIDATE_HTTP,
        ("relai_ui:stop", "tools/call") => OBSERVED_UI_STOP,
        ("relai_ui:console", "tools/call") => OBSERVED_UI_CONSOLE,
        ("relai_ui:network", "tools/call") => OBSERVED_UI_NETWORK,
        ("relai_ui:viewport", "tools/call") => OBSERVED_UI_VIEWPORT,
        ("relai_ui:snapshot", "tools/call") => OBSERVED_UI_SNAPSHOT,
        ("relai_ui:screenshot", "tools/call") => OBSERVED_UI_SCREENSHOT,
        ("relai_ui:reload", "tools/call") => OBSERVED_UI_RELOAD,
        ("relai_ui:interact", "tools/call") => OBSERVED_UI_INTERACT,
        ("relai_ui:navigate", "tools/call") => OBSERVED_UI_NAVIGATE,
        ("relai_ui:start", "tools/call") => OBSERVED_UI_START,
        ("relai_browser:handoff", "tools/call") => OBSERVED_BROWSER_HANDOFF,
        ("relai_browser:start", "tools/call") => OBSERVED_BROWSER_START,
        ("relai_browser:download", "tools/call") => OBSERVED_BROWSER_DOWNLOAD,
        ("relai_browser:screenshot", "tools/call") => OBSERVED_BROWSER_SCREENSHOT,
        ("relai_browser:interact", "tools/call") => OBSERVED_BROWSER_INTERACT,
        ("relai_browser:status", "tools/call") => OBSERVED_BROWSER_STATUS,
        ("relai_browser:tabs", "tools/call") => OBSERVED_BROWSER_TABS,
        ("relai_browser:open_tab", "tools/call") => OBSERVED_BROWSER_OPEN_TAB,
        ("relai_browser:stop", "tools/call") => OBSERVED_BROWSER_STOP,
        ("relai_browser:close_tab", "tools/call") => OBSERVED_BROWSER_CLOSE_TAB,
        ("relai_browser:navigate", "tools/call") => OBSERVED_BROWSER_NAVIGATE,
        ("relai_browser:snapshot", "tools/call") => OBSERVED_BROWSER_SNAPSHOT,
        ("relai_browser:resume", "tools/call") => OBSERVED_BROWSER_RESUME,
        ("relai_browser:upload", "tools/call") => OBSERVED_BROWSER_UPLOAD,
        ("relai_computer:status", "tools/call") => OBSERVED_COMPUTER_STATUS,
        ("relai_computer:batch", "tools/call") => OBSERVED_COMPUTER_BATCH,
        ("relai_computer:displays", "tools/call") => OBSERVED_COMPUTER_DISPLAYS,
        ("relai_desktop:reveal_path", "tools/call") => OBSERVED_DESKTOP_REVEAL,
        ("relai_desktop:launch_application", "tools/call") => OBSERVED_DESKTOP_APPLICATION,
        ("relai_desktop:open_path", "tools/call") => OBSERVED_DESKTOP_OPEN_PATH,
        ("relai_desktop:open_uri", "tools/call") => OBSERVED_DESKTOP_OPEN_URI,
        ("relai_computer:stop", "tools/call") => OBSERVED_COMPUTER_STOP,
        ("relai_computer:approve_app", "tools/call") => OBSERVED_COMPUTER_APPROVE,
        ("relai_computer:revoke_app", "tools/call") => OBSERVED_COMPUTER_REVOKE,
        ("relai_inspect:symbol", "tools/call") => OBSERVED_INSPECT_SYMBOL,
        ("relai_inspect:trace", "tools/call") => OBSERVED_INSPECT_TRACE,
        ("relai_inspect:related", "tools/call") => OBSERVED_INSPECT_RELATED,
        ("relai_inspect:architecture", "tools/call") => OBSERVED_INSPECT_ARCHITECTURE,
        ("relai_search:semantic", "tools/call") => OBSERVED_SEARCH_SEMANTIC,
        ("relai_compose:default", "tools/call") => OBSERVED_COMPOSE,
        ("relai_inspect:audit", "tools/call") => OBSERVED_INSPECT_AUDIT,
        ("relai_inspect:definition", "tools/call") => OBSERVED_INSPECT_DEFINITION,
        ("relai_inspect:impact", "tools/call") => OBSERVED_INSPECT_IMPACT,
        ("relai_inspect:implementation", "tools/call") => OBSERVED_INSPECT_IMPLEMENTATION,
        ("relai_inspect:hover", "tools/call") => OBSERVED_INSPECT_HOVER,
        ("relai_inspect:references", "tools/call") => OBSERVED_INSPECT_REFERENCES,
        ("relai_inspect:diagnostics", "tools/call") => OBSERVED_INSPECT_DIAGNOSTICS,
        ("relai_validate:checks", "tools/call") => OBSERVED_CHECKS,
        ("relai_validate:diagnostics", "tools/call") => OBSERVED_DIAGNOSTICS,
        _ => return None,
    };
    Some(format!(
        "{marker}{} {} {}",
        trace.child_pid, d.method, d.correlation
    ))
}

const UI_START_INTERRUPTED: &[u8] = b"REL_AI_ACCEPTANCE_UI_START_INTERRUPTED=";
const OBSERVED_UI_START_INTERRUPTED: &str = "RELAI_DEB_UI_START_INTERRUPTED=";

fn ui_start_interrupted_prefix(line: &[u8]) -> Option<&str> {
    let prefix = line.strip_suffix(b"\n")?;
    if !prefix.is_empty() && b"01234567".starts_with(prefix) {
        std::str::from_utf8(prefix).ok()
    } else {
        None
    }
}

fn read_ready_receipt(
    stderr: impl io::Read,
    ready: mpsc::Sender<Option<u16>>,
    mut observer: Option<impl Write>,
) -> bool {
    let mut receipt_sent = false;
    let mut reader = BufReader::new(stderr);
    let mut line = Vec::new();
    loop {
        line.clear();
        // Keep the ordinary supervisor unchanged. In observation mode even
        // a malformed line cannot grow the receipt accumulator without bound.
        const MAX_OBSERVED_LINE: u64 = 16 * 1024;
        let read = if observer.is_some() {
            (&mut reader)
                .take(MAX_OBSERVED_LINE)
                .read_until(b'\n', &mut line)
        } else {
            reader.read_until(b'\n', &mut line)
        };
        match read {
            Ok(0) => {
                if let Some(sink) = &mut observer {
                    let _ = writeln!(sink, "{OBSERVED_READ}end");
                }
                break;
            }
            Err(_) => return false, // No end marker: incomplete evidence cannot pass.
            Ok(_) => {}
        }
        if let Some(sink) = &mut observer {
            if line.len() as u64 == MAX_OBSERVED_LINE && !line.ends_with(b"\n") {
                let _ = writeln!(sink, "{OBSERVED_READ}invalid");
                if reader.skip_until(b'\n').is_err() {
                    return false;
                }
                continue;
            }
            // Independent diagnostic, never a production dispatch or an
            // installed proof row. Forward only a complete fixed prefix.
            if let Some(stage) = line.strip_prefix(UI_START_INTERRUPTED) {
                let stage = if receipt_sent {
                    ui_start_interrupted_prefix(stage).unwrap_or("invalid")
                } else {
                    "invalid"
                };
                let _ = writeln!(sink, "{OBSERVED_UI_START_INTERRUPTED}{stage}");
                continue;
            }
            if let Some(frame) = line.strip_prefix(DISPATCH_LINE) {
                let observation = if receipt_sent {
                    deb_action_observation(frame)
                } else {
                    None
                };
                if let Some(observation) = observation {
                    let _ = writeln!(sink, "{observation}");
                } else {
                    let _ = writeln!(sink, "{OBSERVED_READ}invalid");
                }
                continue;
            }
        }
        if receipt_sent {
            continue;
        }
        let Some(port) = std::str::from_utf8(&line)
            .ok()
            .and_then(parse_ready_receipt)
        else {
            continue;
        };
        receipt_sent = true;
        let _ = ready.send(Some(port));
    }
    if !receipt_sent {
        let _ = ready.send(None);
    }
    receipt_sent
}

fn parse_ready_receipt(line: &str) -> Option<u16> {
    let start = line.find(READY_PREFIX)? + READY_PREFIX.len();
    let authority = &line[start..].split_whitespace().next()?;
    authority
        .rsplit_once(':')?
        .1
        .parse()
        .ok()
        .filter(|port| *port > 0)
}

fn allowlisted_environment() -> Vec<(OsString, OsString)> {
    // Keep the existing stock service allowlist, but never inherit launch
    // authority (host, port, bearer, auth bypass, isolation or control).
    const ALLOWED: &[&str] = &[
        "ALLUSERSPROFILE",
        "APPDATA",
        "CI",
        "COLORTERM",
        "CommonProgramFiles",
        "CommonProgramFiles(x86)",
        "CommonProgramW6432",
        "ComSpec",
        "DriverData",
        "GIT_EXEC_PATH",
        "HOME",
        "HOMEDRIVE",
        "HOMEPATH",
        "LANG",
        "LC_ALL",
        "LOCALAPPDATA",
        "LOGONSERVER",
        "NUMBER_OF_PROCESSORS",
        "OS",
        "PATH",
        "PATHEXT",
        "PROCESSOR_ARCHITECTURE",
        "PROCESSOR_IDENTIFIER",
        "PROCESSOR_LEVEL",
        "PROCESSOR_REVISION",
        "ProgramData",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "PSModulePath",
        "PUBLIC",
        "SHELL",
        "SystemDrive",
        "SystemRoot",
        "TEMP",
        "TERM",
        "TERM_PROGRAM",
        "TMP",
        "TMPDIR",
        "USERDOMAIN",
        "USERDOMAIN_ROAMINGPROFILE",
        "USERNAME",
        "USERPROFILE",
        "WINDIR",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CONFIG_DIRS",
        "XDG_DATA_DIRS",
        "XDG_RUNTIME_DIR",
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "DBUS_SESSION_BUS_ADDRESS",
        "LC_CTYPE",
        "TZ",
        "REL_AI_MCP_DEBUG",
        "REL_AI_MCP_GIT",
        "REL_AI_MCP_MAX_BODY_BYTES",
        "REL_AI_MCP_MAX_TOOL_RESULT_BYTES",
        "REL_AI_MCP_MAX_TOOL_RESULT_CHARS",
        "REL_AI_MCP_MAX_TOOL_TEXT_BYTES",
        "REL_AI_MCP_TASK_IDLE_MS",
        "REL_AI_MCP_TRANSPORT_TIMING",
        "REL_AI_MCP_WORKSPACE_STATE_TTL_MS",
        "REL_AI_MAINTAINER_USAGE_ENDPOINT",
        "REL_AI_MAINTAINER_DIAGNOSTICS_ENDPOINT",
        "REL_AI_OTEL_EXPORTER_OTLP_ENDPOINT",
        "REL_AI_OTEL_SAMPLE_RATIO",
        "REL_AI_UI_CHROMIUM_PATH",
        "REL_AI_ZOEKT_INDEX",
        "REL_AI_ZOEKT_SEARCH",
        "npm_execpath",
    ];
    std::env::vars_os()
        .filter(|(key, _)| {
            let key = key.to_string_lossy();
            ALLOWED
                .iter()
                .any(|allowed| key.eq_ignore_ascii_case(allowed))
        })
        .collect()
}

enum OwnerHealthProbe {
    NotProbed,
    Health,
    UnauthenticatedMcp,
    AuthenticatedMcp,
}

#[cfg(target_os = "macos")]
impl OwnerHealthProbe {
    fn label(&self) -> &'static str {
        match self {
            Self::NotProbed => "not-probed",
            Self::Health => "health",
            Self::UnauthenticatedMcp => "unauthenticated-mcp",
            Self::AuthenticatedMcp => "authenticated-mcp",
        }
    }
}

// Outcome of the last failed check, not a replacement for its HTTP status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OwnerHttpFailure {
    NotProbed,
    NoAddress,
    ConnectRefused,
    ConnectTimeout,
    ConnectError,
    WriteError,
    ReadTimeout,
    ReadError,
    ResponseEof,
    StatusUnparsed,
    UnexpectedStatus,
}

#[cfg(target_os = "macos")]
impl OwnerHttpFailure {
    fn label(self) -> &'static str {
        match self {
            Self::NotProbed => "not-probed",
            Self::NoAddress => "no-address",
            Self::ConnectRefused => "connect-refused",
            Self::ConnectTimeout => "connect-timeout",
            Self::ConnectError => "connect-error",
            Self::WriteError => "write-error",
            Self::ReadTimeout => "read-timeout",
            Self::ReadError => "read-error",
            Self::ResponseEof => "response-eof",
            Self::StatusUnparsed => "status-unparsed",
            Self::UnexpectedStatus => "unexpected-status",
        }
    }
}

fn health_check(port: u16, token: &str) -> Result<(), (OwnerHealthProbe, OwnerHttpFailure)> {
    let deadline = Instant::now() + HEALTH_TIMEOUT;
    let mut failed = (OwnerHealthProbe::NotProbed, OwnerHttpFailure::NotProbed);
    while Instant::now() < deadline {
        failed = if let Err(outcome) = expect_status(request_status(port, "/health", None), 200) {
            (OwnerHealthProbe::Health, outcome)
        } else if let Err(outcome) = expect_status(request_status(port, "/mcp", None), 401) {
            (OwnerHealthProbe::UnauthenticatedMcp, outcome)
        } else if let Err(outcome) = expect_status(request_status(port, "/mcp", Some(token)), 405) {
            (OwnerHealthProbe::AuthenticatedMcp, outcome)
        } else {
            return Ok(());
        };
        thread::sleep(HEALTH_POLL_INTERVAL);
    }
    Err(failed)
}

fn expect_status(
    received: Result<u16, OwnerHttpFailure>,
    expected: u16,
) -> Result<(), OwnerHttpFailure> {
    match received? {
        status if status == expected => Ok(()),
        _ => Err(OwnerHttpFailure::UnexpectedStatus),
    }
}

fn request_status(port: u16, path: &str, token: Option<&str>) -> Result<u16, OwnerHttpFailure> {
    let address = (LOOPBACK_HOST, port)
        .to_socket_addrs()
        .ok()
        .and_then(|mut addresses| addresses.next())
        .ok_or(OwnerHttpFailure::NoAddress)?;
    let mut stream = TcpStream::connect_timeout(&address, POLL_INTERVAL * 4).map_err(|error| {
        match error.kind() {
            io::ErrorKind::ConnectionRefused => OwnerHttpFailure::ConnectRefused,
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => OwnerHttpFailure::ConnectTimeout,
            _ => OwnerHttpFailure::ConnectError,
        }
    })?;
    let _ = stream.set_read_timeout(Some(POLL_INTERVAL * 4));
    let authorization = token
        .map(|token| format!("Authorization: Bearer {token}\r\n"))
        .unwrap_or_default();
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {LOOPBACK_HOST}:{port}\r\n{authorization}Connection: close\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|_| OwnerHttpFailure::WriteError)?;
    let mut response = [0_u8; 1024];
    let size = stream
        .read(&mut response)
        .map_err(|error| match error.kind() {
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => OwnerHttpFailure::ReadTimeout,
            _ => OwnerHttpFailure::ReadError,
        })?;
    if size == 0 {
        return Err(OwnerHttpFailure::ResponseEof);
    }
    String::from_utf8_lossy(&response[..size])
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|status| status.parse().ok())
        .ok_or(OwnerHttpFailure::StatusUnparsed)
}

fn canonical_matches(path: &Path, canonical: &Path) -> bool {
    #[cfg(windows)]
    {
        fn normalize(path: &Path) -> String {
            let mut value = path.to_string_lossy().replace('/', "\\");
            if let Some(rest) = value.strip_prefix(r"\\?\UNC\") {
                value = format!(r"\\{rest}");
            } else if let Some(rest) = value.strip_prefix(r"\\?\") {
                value = rest.to_owned();
            }
            value
                .trim_end_matches(|character| character == '\\' || character == '/')
                .to_ascii_lowercase()
        }
        normalize(path) == normalize(canonical)
    }
    #[cfg(not(windows))]
    {
        path == canonical
    }
}

fn trusted_file(path: PathBuf, executable: bool, label: &str) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err(format!("{label} path must be absolute"));
    }
    let metadata = fs::symlink_metadata(&path).map_err(|_| format!("{label} is unavailable"))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(format!("{label} is not a regular file"));
    }
    #[cfg(unix)]
    if executable {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return Err(format!("{label} is not executable"));
        }
    }
    #[cfg(not(unix))]
    let _ = executable;
    let canonical = path
        .canonicalize()
        .map_err(|_| format!("{label} is unavailable"))?;
    if !canonical_matches(&path, &canonical) {
        return Err(format!("{label} is redirected"));
    }
    Ok(path)
}

fn trusted_directory(path: PathBuf, label: &str) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err(format!("{label} path must be absolute"));
    }
    let metadata = fs::symlink_metadata(&path).map_err(|_| format!("{label} is unavailable"))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(format!("{label} is not a regular directory"));
    }
    let canonical = path
        .canonicalize()
        .map_err(|_| format!("{label} is unavailable"))?;
    if !canonical_matches(&path, &canonical) {
        return Err(format!("{label} is redirected"));
    }
    Ok(path)
}

/// Require the owner-created bearer token before launching any local listener.
/// The token is validated in place and never returned, logged or copied to argv.
pub fn validate_saved_auth(state_dir: &Path) -> Result<(), String> {
    read_saved_auth(state_dir).map(|_| ())
}

fn read_saved_auth(state_dir: &Path) -> Result<String, String> {
    let state_dir = trusted_directory(state_dir.to_path_buf(), "HTTP service state directory")?;
    let env_file = trusted_file(state_dir.join(".env"), false, "HTTP service credentials")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&env_file)
            .map_err(|_| "HTTP service credentials are unavailable".to_owned())?
            .permissions()
            .mode();
        if mode & 0o077 != 0 {
            return Err("HTTP service credentials are too broadly readable".into());
        }
    }
    let contents = fs::read_to_string(env_file)
        .map_err(|_| "HTTP service credentials are unavailable".to_owned())?;
    let token = contents.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        if key.trim() != "REL_AI_MCP_TOKEN" {
            return None;
        }
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
            .or_else(|| {
                value
                    .strip_prefix('\'')
                    .and_then(|value| value.strip_suffix('\''))
            })
            .unwrap_or(value)
            .trim();
        (!value.is_empty()).then_some(value)
    });
    token
        .map(str::to_owned)
        .ok_or_else(|| "HTTP service bearer credentials are not configured".into())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn macos_service_profile_distinguishes_explicit_default_from_implicit_home() {
        use relai_config_domain::ConfigLocation;

        // No subprocess or file access. The config, controls and data roots
        // are deliberately distinct; an explicit default still wins.
        let home = Path::new("/fixture/owner");
        let controls = home.join(".rel-ai-mcp");
        let store = home.join("configured-store");
        let other = home.join("override");
        for (value, custom, expected_control, expected_store) in [
            (None, false, &controls, &controls),
            (None, true, &controls, &store),
            (Some(Path::new("")), true, &controls, &store),
            (Some(other.as_path()), true, &other, &other),
            (Some(controls.as_path()), true, &controls, &controls),
            (Some(Path::new("owner/override")), true, &other, &other),
        ] {
            let source = ConfigLocation::from_parts(
                home.to_owned(),
                PathBuf::from("/fixture"),
                Some(OsString::from("/fixture/elsewhere/config.json")),
                value.map(|path| path.as_os_str().to_owned()),
            )
            .unwrap();
            let profile = MacServiceProfile::capture(&source);
            let mut child = Command::new("/not-launched");
            child
                .env_clear()
                .env("HOME", "/wrong-home")
                .env("REL_AI_MCP_STATE_DIR", expected_control);
            profile.bind(&mut child, expected_control).unwrap();
            let vars: std::collections::BTreeMap<_, _> = child
                .get_envs()
                .filter_map(|(k, v)| v.map(|v| (k, Path::new(v))))
                .collect();
            assert_eq!(vars[std::ffi::OsStr::new("HOME")], home);
            let explicit = vars
                .get(std::ffi::OsStr::new("REL_AI_MCP_STATE_DIR"))
                .copied();
            assert_eq!(
                explicit,
                source.state_override().map(|_| expected_control.as_path())
            );
            let data = explicit.unwrap_or(if custom { &store } else { &controls });
            assert_eq!(data, expected_store.as_path());
            assert!(profile.bind(&mut child, &store).is_err());
        }
    }

    #[test]
    fn ui_start_diagnostic_is_strict_separate_and_opt_in() {
        let ready = format!("{READY_PREFIX}127.0.0.1:3333\n");
        let input = [
            b"REL_AI_ACCEPTANCE_UI_START_INTERRUPTED=01\n".as_slice(),
            ready.as_bytes(),
            b"REL_AI_ACCEPTANCE_UI_START_INTERRUPTED=0123\n",
            b"REL_AI_ACCEPTANCE_UI_START_INTERRUPTED=013\n",
            b"REL_AI_ACCEPTANCE_UI_START_INTERRUPTED=0123 sensitive\n",
            b"REL_AI_ACCEPTANCE_UI_START_INTERRUPTED=0123",
        ]
        .concat();
        let sample = |enabled| {
            let (tx, rx) = mpsc::channel();
            let mut bytes = Vec::new();
            read_ready_receipt(input.as_slice(), tx, if enabled { Some(&mut bytes) } else { None });
            assert_eq!(rx.recv().unwrap(), Some(3333));
            String::from_utf8(bytes).unwrap()
        };
        assert_eq!(sample(false), "");
        assert_eq!(
            sample(true),
            format!("{p}invalid\n{p}0123\n{p}invalid\n{p}invalid\n{p}invalid\n{OBSERVED_READ}end\n",
                p = OBSERVED_UI_START_INTERRUPTED)
        );
    }

    #[test]
    fn read_trace_is_opt_in_strict_and_drained_through_eof() {
        let id = "d3151e7a-b506-45f1-bf9c-5c6b8f28dc73";
        let frame = serde_json::json!({"childPid": 314, "productionDispatch": {
            "entrypoint": "installed-production-default", "method": "tools/call",
            "handler": "rust", "implementationCrate": "relai-mcp",
            "routedBinding": "relai_read:default", "transport": "streamable-http",
            "usedLegacyFallback": false, "correlation": id
        }});
        let line = format!("{DISPATCH_FLAG}={frame}\n");
        let ready = format!("{READY_PREFIX}127.0.0.1:3333\n");
        let input = [
            ready.as_bytes(),
            line.as_bytes(),
            b"\xff ignored\n",
            line.as_bytes(),
        ]
        .concat();
        let sample = |data: &[u8], enabled: bool| {
            let (tx, rx) = mpsc::channel();
            let mut bytes = Vec::new();
            read_ready_receipt(data, tx, enabled.then_some(&mut bytes));
            assert_eq!(rx.recv().unwrap(), Some(3333));
            String::from_utf8(bytes).unwrap()
        };
        assert_eq!(sample(&input, false), "");
        let row = format!("{OBSERVED_READ}314 tools/call {id}\n");
        assert_eq!(
            sample(&input, true),
            format!("{row}{row}{OBSERVED_READ}end\n")
        );
        let exec = line.replace("relai_read:default", "relai_exec:default");
        assert_eq!(
            sample(format!("{ready}{line}{exec}").as_bytes(), true),
            format!("{row}{OBSERVED_EXEC}314 tools/call {id}\n{OBSERVED_READ}end\n")
        );
        for (binding, tag) in [
            ("relai_work:history", OBSERVED_HISTORY),
            ("relai_work:goal_status", OBSERVED_GOAL_STATUS),
            ("relai_work:goal_pause", OBSERVED_GOAL_PAUSE),
            ("relai_work:goal_stop", OBSERVED_GOAL_STOP),
            ("relai_work:goal_resume", OBSERVED_GOAL_RESUME),
            ("relai_work:goal_update", OBSERVED_GOAL_UPDATE),
            ("relai_work:result", OBSERVED_RESULT),
            ("relai_work:status", OBSERVED_STATUS),
            ("relai_work:begin", OBSERVED_BEGIN),
            ("relai_work:plan", OBSERVED_PLAN),
            ("relai_work:context", OBSERVED_CONTEXT),
            ("relai_work:stop", OBSERVED_WORK_STOP),
            ("relai_work:cancel", OBSERVED_WORK_CANCEL),
            ("relai_work:finish", OBSERVED_WORK_FINISH),
            ("relai_work:complete", OBSERVED_WORK_COMPLETE),
            ("relai_search:text", OBSERVED_SEARCH),
            ("relai_snapshot:default", OBSERVED_SNAPSHOT),
            ("relai_process:list", OBSERVED_PROCESS_LIST),
            ("relai_process:read", OBSERVED_PROCESS_READ),
            ("relai_process:write", OBSERVED_PROCESS_WRITE),
            ("relai_process:start", OBSERVED_PROCESS_START),
            ("relai_process:stop", OBSERVED_PROCESS_STOP),
            ("relai_publish:commit", OBSERVED_COMMIT),
            ("relai_publish:push", OBSERVED_PUSH),
            ("relai_publish:draft_pr", OBSERVED_DRAFT_PR),
            ("relai_changes:diff", OBSERVED_DIFF),
            ("relai_changes:tidy_plan", OBSERVED_TIDY_PLAN),
            ("relai_changes:tidy_run", OBSERVED_TIDY_RUN),
            ("relai_edit:default", OBSERVED_EDIT),
            ("relai_changes:restore", OBSERVED_RESTORE),
            ("relai_changes:checkpoint", OBSERVED_CHECKPOINT),
            ("relai_changes:replay", OBSERVED_REPLAY),
            ("relai_validate:http", OBSERVED_VALIDATE_HTTP),
            ("relai_ui:stop", OBSERVED_UI_STOP),
            ("relai_ui:console", OBSERVED_UI_CONSOLE),
            ("relai_ui:network", OBSERVED_UI_NETWORK),
            ("relai_ui:viewport", OBSERVED_UI_VIEWPORT),
            ("relai_ui:snapshot", OBSERVED_UI_SNAPSHOT),
            ("relai_ui:screenshot", OBSERVED_UI_SCREENSHOT),
            ("relai_ui:reload", OBSERVED_UI_RELOAD),
            ("relai_ui:interact", OBSERVED_UI_INTERACT),
            ("relai_ui:navigate", OBSERVED_UI_NAVIGATE),
            ("relai_ui:start", OBSERVED_UI_START),
            ("relai_browser:handoff", OBSERVED_BROWSER_HANDOFF),
            ("relai_browser:start", OBSERVED_BROWSER_START),
            ("relai_browser:download", OBSERVED_BROWSER_DOWNLOAD),
            ("relai_browser:screenshot", OBSERVED_BROWSER_SCREENSHOT),
            ("relai_browser:interact", OBSERVED_BROWSER_INTERACT),
            ("relai_browser:status", OBSERVED_BROWSER_STATUS),
            ("relai_browser:tabs", OBSERVED_BROWSER_TABS),
            ("relai_browser:open_tab", OBSERVED_BROWSER_OPEN_TAB),
            ("relai_browser:stop", OBSERVED_BROWSER_STOP),
            ("relai_browser:close_tab", OBSERVED_BROWSER_CLOSE_TAB),
            ("relai_browser:navigate", OBSERVED_BROWSER_NAVIGATE),
            ("relai_browser:snapshot", OBSERVED_BROWSER_SNAPSHOT),
            ("relai_browser:resume", OBSERVED_BROWSER_RESUME),
            ("relai_browser:upload", OBSERVED_BROWSER_UPLOAD),
            ("relai_computer:status", OBSERVED_COMPUTER_STATUS),
            ("relai_computer:batch", OBSERVED_COMPUTER_BATCH),
            ("relai_computer:displays", OBSERVED_COMPUTER_DISPLAYS),
            ("relai_computer:stop", OBSERVED_COMPUTER_STOP),
            ("relai_computer:approve_app", OBSERVED_COMPUTER_APPROVE),
            ("relai_computer:revoke_app", OBSERVED_COMPUTER_REVOKE),
            ("relai_inspect:diagnostics", OBSERVED_INSPECT_DIAGNOSTICS),
            ("relai_inspect:symbol", OBSERVED_INSPECT_SYMBOL),
            ("relai_inspect:trace", OBSERVED_INSPECT_TRACE),
            ("relai_inspect:related", OBSERVED_INSPECT_RELATED),
            ("relai_inspect:architecture", OBSERVED_INSPECT_ARCHITECTURE),
            ("relai_compose:default", OBSERVED_COMPOSE),
            ("relai_inspect:audit", OBSERVED_INSPECT_AUDIT),
            ("relai_search:semantic", OBSERVED_SEARCH_SEMANTIC),
            ("relai_inspect:definition", OBSERVED_INSPECT_DEFINITION),
            ("relai_inspect:impact", OBSERVED_INSPECT_IMPACT),
            ("relai_inspect:implementation", OBSERVED_INSPECT_IMPLEMENTATION),
            ("relai_inspect:hover", OBSERVED_INSPECT_HOVER),
            ("relai_inspect:references", OBSERVED_INSPECT_REFERENCES),
            ("relai_validate:checks", OBSERVED_CHECKS),
            ("relai_validate:diagnostics", OBSERVED_DIAGNOSTICS),
        ] {
            let valid = line.replace("relai_read:default", binding);
            assert_eq!(
                sample(format!("{ready}{valid}").as_bytes(), true),
                format!("{tag}314 tools/call {id}\n{OBSERVED_READ}end\n")
            );
            let invalid = valid.replace("tools/call", "resources/read");
            assert_eq!(
                sample(format!("{ready}{invalid}").as_bytes(), true),
                format!("{OBSERVED_READ}invalid\n{OBSERVED_READ}end\n")
            );
        }
        let oversized = format!("{ready}{}{}", "x".repeat(32 * 1024), line);
        assert_eq!(
            sample(format!("{oversized}{line}").as_bytes(), true),
            format!("{OBSERVED_READ}invalid\n{row}{OBSERVED_READ}end\n")
        );
        for bad in [
            line.replace("false", "true"),
            line.replace("relai_read:default", "foreign"),
            line.replace("relai_read:default", "relai_work:begin")
                .replace("tools/call", "resources/read"),
            line.replace("relai_read:default", "relai_search:unknown"),
            exec.replace("tools/call", "resources/read"),
            line.replace("tools/call", "tools/list"),
            line.replace(id, "private"),
            line.replace(
                "\"childPid\":314",
                "\"childPid\":314,\"foreign\":\"private\"",
            ),
            line.replace("\"childPid\":314", "\"childPid\":314,\"childPid\":315"),
            line.trim_end().to_owned(),
            format!("{DISPATCH_FLAG}={}\n", "x".repeat(513)),
        ] {
            let log = format!("{line}{ready}{bad}");
            assert_eq!(
                sample(log.as_bytes(), true),
                format!("{OBSERVED_READ}invalid\n{OBSERVED_READ}invalid\n{OBSERVED_READ}end\n")
            );
        }
    }

    #[test]
    fn injected_command_starts_on_receipt_and_stops_through_parent_control() {
        use std::net::TcpListener;

        let root = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind((LOOPBACK_HOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let health = thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0_u8; 512];
                let size = stream.read(&mut request).unwrap();
                let request = String::from_utf8_lossy(&request[..size]);
                let response = if request.starts_with("GET /health ") {
                    "HTTP/1.1 200 OK"
                } else if request.starts_with("GET /mcp ")
                    && request.contains("Authorization: Bearer fixture-token")
                {
                    "HTTP/1.1 405 Method Not Allowed"
                } else {
                    "HTTP/1.1 401 Unauthorized"
                };
                let response =
                    format!("{response}\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
                stream.write_all(response.as_bytes()).unwrap();
            }
        });
        let script = root.path().join("service-fixture.sh");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\n[ -n \"$REL_AI_MCP_STATE_DIR\" ] || exit 41\nprintf '%s\\n' '[rel-ai-mcp] HTTP server listening on http://127.0.0.1:{port}' >&2\nwhile IFS= read -r command; do [ \"$command\" = shutdown ] && exit 0; done\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        let shell = PathBuf::from("/bin/sh").canonicalize().unwrap();
        let command = NodeServiceCommand::from_trusted_paths(&shell, &script, root.path()).unwrap();
        assert_eq!(command.command_line().1, script);
        let config = root.path().join("config.json");
        fs::write(&config, b"{}").unwrap();
        let env_file = root.path().join(".env");
        fs::write(&env_file, b"REL_AI_MCP_TOKEN=fixture-token\n").unwrap();
        fs::set_permissions(&env_file, fs::Permissions::from_mode(0o600)).unwrap();
        let mut service = ServiceSupervisor::start(command, &config, root.path()).unwrap();
        assert_eq!(
            service.status(),
            ServiceStatus {
                state: ServiceState::Running,
                port: Some(port)
            }
        );
        let stopped = service.stop();
        assert!(stopped.clean);
        assert_eq!(stopped.exit_code, Some(0));
        assert!(!stopped.signaled);
        assert_eq!(
            service.status(),
            ServiceStatus {
                state: ServiceState::Stopped,
                port: None
            }
        );
        health.join().unwrap();
    }

    #[test]
    fn auth_gate_rejects_missing_or_world_readable_credentials() {
        let root = tempfile::tempdir().unwrap();
        assert!(validate_saved_auth(root.path()).is_err());
        let env_file = root.path().join(".env");
        fs::write(&env_file, b"REL_AI_MCP_TOKEN=fixture-token\n").unwrap();
        fs::set_permissions(&env_file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(validate_saved_auth(root.path()).is_err());
        fs::set_permissions(&env_file, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(validate_saved_auth(root.path()).is_ok());
    }

    #[test]
    fn nonzero_child_exit_is_not_reported_as_clean() {
        use std::os::unix::process::ExitStatusExt;

        let result = ServiceStopResult::from_exit(Some(ExitStatus::from_raw(7 << 8)), false, false);
        assert!(!result.clean);
        assert_eq!(result.exit_code, Some(7));
        assert!(!result.signaled);
    }

    fn owned_stop_fixture(command: &str) -> ServiceSupervisor {
        let mut child = Command::new("/bin/sh")
            .args([
                "-c",
                &format!("printf '%s\\n' '{READY_PREFIX}127.0.0.1:3333' >&2; {command}"),
            ])
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let (tx, rx) = mpsc::channel();
        let stderr = child.stderr.take().unwrap();
        let reader = thread::spawn(move || read_ready_receipt(stderr, tx, None::<io::Sink>));
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), Some(3333));
        ServiceSupervisor {
            status: Arc::new(Mutex::new(ServiceStatus {
                state: ServiceState::Running,
                port: Some(3333),
            })),
            stdin: child.stdin.take(),
            child: Some(child),
            stderr_reader: Some(reader),
            last_stop: None,
        }
    }

    #[test]
    fn previous_exit_zero_is_not_an_owned_drain() {
        let mut service = owned_stop_fixture("exit 0");
        assert!(service.child.as_mut().unwrap().wait().unwrap().success());
        let result = service.stop();
        assert_eq!(result.exit_code, Some(0));
        assert!(!result.clean && !result.orphaned && !result.forced);
        assert_eq!(service.status().state, ServiceState::Unavailable);
        assert_eq!(service.stop(), result);
    }

    #[test]
    fn nonzero_shutdown_stays_unavailable() {
        let mut service = owned_stop_fixture(
            "IFS= read -r request && [ \"$request\" = shutdown ] && exit 7; exit 8",
        );
        let result = service.stop();
        assert_eq!(result.exit_code, Some(7));
        assert!(!result.clean && !result.orphaned && !result.forced);
        assert_eq!(service.status().state, ServiceState::Unavailable);
        assert_eq!(service.stop(), result);
    }

    #[test]
    fn parent_control_eof_is_not_a_requested_shutdown() {
        let mut service = owned_stop_fixture("IFS= read -r request && exit 9; exit 0");
        drop(service.stdin.take());
        let result = service.stop();
        assert_eq!(result.exit_code, Some(0));
        assert!(!result.clean);
        assert_eq!(service.status().state, ServiceState::Unavailable);
    }

    #[test]
    fn ready_followed_by_stream_failure_is_not_a_complete_drain() {
        struct Failed;
        impl Read for Failed {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("inert fixture"))
            }
        }
        let (tx, rx) = mpsc::channel();
        let ready = format!("{READY_PREFIX}127.0.0.1:3333\n");
        let mut output = Vec::new();
        assert!(!read_ready_receipt(
            ready.as_bytes().chain(Failed),
            tx,
            Some(&mut output)
        ));
        assert_eq!(rx.recv().unwrap(), Some(3333));
        assert!(output.is_empty());
    }

    #[test]
    fn unexpected_child_exit_is_reported_as_unavailable() {
        let child = Command::new("/bin/sh")
            .args(["-c", "exit 7"])
            .spawn()
            .unwrap();
        let status = Arc::new(Mutex::new(ServiceStatus {
            state: ServiceState::Running,
            port: Some(3333),
        }));
        let mut service = ServiceSupervisor {
            status,
            child: Some(child),
            stdin: None,
            stderr_reader: None,
            last_stop: None,
        };
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline && service.status().state == ServiceState::Running {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            service.status(),
            ServiceStatus {
                state: ServiceState::Unavailable,
                port: None
            }
        );
        let _ = service.stop();
    }

    #[test]
    #[ignore = "requires the exact packaged Node runtime and source CLI"]
    fn native_owner_supervises_the_real_http_cli_and_releases_its_port() {
        use std::net::{TcpListener, TcpStream};

        let node = std::env::var_os("RELAI_TEST_NODE")
            .expect("RELAI_TEST_NODE must name the exact Node runtime for this test");
        let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        let entry = repo.join("bin/rel-ai-mcp-http.js");
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        fs::create_dir(&state).unwrap();
        let config = state.join("config.json");
        fs::write(
            &config,
            br#"{"version":7,"stateDir":"state","workspaces":{}}"#,
        )
        .unwrap();
        let env_file = state.join(".env");
        let token = "real-cli-test-token";
        fs::write(&env_file, format!("REL_AI_MCP_TOKEN={token}\n")).unwrap();
        fs::set_permissions(&env_file, fs::Permissions::from_mode(0o600)).unwrap();
        let command = NodeServiceCommand::from_trusted_paths(node, &entry, &repo).unwrap();
        let probe = TcpListener::bind((LOOPBACK_HOST, 0)).unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        let started = Instant::now();
        let mut service = ServiceSupervisor::start_with_options(
            command,
            &config,
            &state,
            ServiceLaunchOptions { port: Some(port) },
        )
        .unwrap();
        assert_eq!(service.status().port, Some(port));
        assert_eq!(request_status(port, "/health", None), Ok(200));
        assert_eq!(request_status(port, "/mcp", None), Ok(401));
        assert_eq!(request_status(port, "/mcp", Some(token)), Ok(405));
        let mut response = TcpStream::connect((LOOPBACK_HOST, port)).unwrap();
        response
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        response
            .write_all(
                format!(
                    "GET /health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .unwrap();
        let mut body = String::new();
        response.read_to_string(&mut body).unwrap();
        assert!(
            body.starts_with("HTTP/1.1 200"),
            "unexpected health response: {body}"
        );
        let stopped = service.stop();
        assert!(stopped.clean);
        assert_eq!(stopped.exit_code, Some(0));
        assert!(!stopped.signaled);
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "real HTTP CLI lifecycle exceeded bounded test window"
        );
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if TcpStream::connect((LOOPBACK_HOST, port)).is_err() {
                if let Ok(listener) = std::net::TcpListener::bind((LOOPBACK_HOST, port)) {
                    drop(listener);
                    return;
                }
            }
            thread::sleep(POLL_INTERVAL);
        }
        panic!("HTTP port {port} was not released after owner shutdown");
    }

    #[test]
    fn resolver_rejects_relative_and_redirected_resources() {
        let root = tempfile::tempdir().unwrap();
        let node = root.path().join("node");
        let entry = root.path().join("entry.js");
        fs::write(&node, b"node").unwrap();
        fs::write(&entry, b"entry").unwrap();
        fs::set_permissions(&node, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(NodeServiceCommand::from_trusted_paths("node", &entry, root.path()).is_err());
        let link = root.path().join("node-link");
        std::os::unix::fs::symlink(&node, &link).unwrap();
        assert!(NodeServiceCommand::from_trusted_paths(&link, &entry, root.path()).is_err());
    }
}
