//! Native owner for the existing local HTTP service.
//!
//! The package contract is narrow: the trusted resource root contains
//! `node-runtime/node` (or `node.exe`), `bin/rel-ai-mcp-http.js`, and a
//! nonempty `relai-service-runtime.json` receipt. No PATH lookup, renderer
//! path, or Electron utility process is accepted. A missing complete payload is
//! an unconfigured development build; a partial payload fails closed.

#[cfg(all(windows, feature = "windows-local-setup"))]
use crate::windows_local_setup;
use relai_config_domain::{ConfigLocation, lexical_absolute};
#[cfg(all(target_os = "linux", feature = "linux-appimage"))]
use relai_mcp::desktop_service::LocalSetupFileIdentity;
use relai_mcp::desktop_service::{
    NodeServiceCommand, ServiceLaunchOptions, ServiceState, ServiceStatus, ServiceStopResult,
    ServiceSupervisor,
};
use serde_json::Value;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use serde_json::json;
use std::fs;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::fs::{File, OpenOptions};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(all(target_os = "linux", feature = "linux-appimage"))]
use std::os::unix::fs::MetadataExt;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::os::unix::fs::OpenOptionsExt;

const NODE_DIRECTORY: &str = "node-runtime";
const NODE_UNIX: &str = "node";
const NODE_WINDOWS: &str = "node.exe";
const HTTP_ENTRY_DIRECTORY: &str = "bin";
const HTTP_ENTRY_FILE: &str = "rel-ai-mcp-http.js";

const SERVICE_RECEIPT: &str = "relai-service-runtime.json";
const LOCAL_SETUP_RECOVERY: &str = "Native local setup was not completed; existing local state was preserved. Restart Rel.AI to use the preserved local service; the connector profile may still require setup to be completed.";

#[cfg(all(target_os = "linux", feature = "linux-appimage"))]
mod appimage_layout;
mod dashboard;
#[cfg(any(
    target_os = "macos",
    all(target_os = "linux", not(feature = "linux-appimage"))
))]
use relai_mcp::unix_local_setup;

#[cfg(all(target_os = "linux", any(not(feature = "linux-appimage"), test)))]
const LINUX_RESOURCE_ROOT: &str = "/usr/libexec/relai-mcp-native-cutover/resources";
#[cfg(all(target_os = "linux", any(not(feature = "linux-appimage"), test)))]
const LINUX_RELEASE_RESOURCE_ROOT: &str = "/usr/libexec/rel-ai-mcp-launcher/resources";

fn service_entry(resource_root: &Path) -> PathBuf {
    // Join each package component separately so the argv entry uses the
    // platform's native separators, including on Windows installs.
    resource_root
        .join(HTTP_ENTRY_DIRECTORY)
        .join(HTTP_ENTRY_FILE)
}

/// The packagers and the Tauri owner must agree on this exact installed root.
/// Development builds can skip the native payload, but a release build cannot
/// quietly reinterpret an unexpected root as a valid installed package.
pub fn trusted_resource_root(resource_root: &Path) -> Result<PathBuf, String> {
    if !resource_root.is_absolute() {
        return Err("native HTTP service resource root must be absolute".into());
    }
    #[cfg(all(target_os = "linux", feature = "linux-appimage"))]
    if resource_root != installed_resource_root()? {
        return Err("native HTTP service resource root is not the mounted AppImage payload".into());
    }
    #[cfg(all(target_os = "linux", not(feature = "linux-appimage")))]
    if resource_root != Path::new(LINUX_RESOURCE_ROOT)
        && resource_root != Path::new(LINUX_RELEASE_RESOURCE_ROOT)
    {
        return Err("native HTTP service resource root is not an installed Debian path".into());
    }
    #[cfg(target_os = "macos")]
    if !resource_root
        .to_string_lossy()
        .ends_with("/Rel.AI MCP.app/Contents/Resources/relai-service")
    {
        return Err(
            "native HTTP service resource root must be Rel.AI MCP.app/Contents/Resources/relai-service".into(),
        );
    }
    #[cfg(windows)]
    if !resource_root
        .file_name()
        .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("resources"))
    {
        return Err("native HTTP service resource root must be $INSTDIR/resources".into());
    }
    Ok(resource_root.to_path_buf())
}

/// Bind each Linux /usr/bin entry point to its fixed package-owned payload.
/// The release binary cannot fall back to the candidate resources.
#[cfg(target_os = "linux")]
pub fn installed_resource_root() -> Result<PathBuf, String> {
    let executable = std::env::current_exe()
        .map_err(|_| "native HTTP service executable location is unavailable".to_owned())?;
    #[cfg(not(feature = "linux-appimage"))]
    let expected = linux_resource_root_for(&executable)?;
    #[cfg(feature = "linux-appimage")]
    let expected =
        appimage_layout::resource_root(&executable).map_err(|error| error.to_string())?;
    let metadata = fs::symlink_metadata(&expected).map_err(|_| {
        format!(
            "native HTTP service resource root is missing: {}",
            expected.display()
        )
    })?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(format!(
            "native HTTP service resource root is not a regular directory: {}",
            expected.display()
        ));
    }
    Ok(expected)
}

#[cfg(all(target_os = "linux", any(not(feature = "linux-appimage"), test)))]
fn linux_resource_root_for(executable: &Path) -> Result<PathBuf, String> {
    if executable == Path::new("/usr/bin/relai-desktop") {
        return Ok(PathBuf::from(LINUX_RESOURCE_ROOT));
    }
    if executable == Path::new("/usr/bin/rel-ai-mcp") {
        return Ok(PathBuf::from(LINUX_RELEASE_RESOURCE_ROOT));
    }
    Err("native HTTP service requires an installed Debian executable".into())
}

/// The installed Windows executable owns the fixed NSIS sibling payload.
#[cfg(windows)]
pub fn windows_installed_resource_root() -> Result<PathBuf, String> {
    let executable = std::env::current_exe()
        .map_err(|_| "native HTTP service executable location is unavailable".to_owned())?;
    windows_resource_root_for(&executable)
}

#[cfg(windows)]
fn windows_resource_root_for(executable: &Path) -> Result<PathBuf, String> {
    use std::os::windows::fs::MetadataExt;

    const REPARSE_POINT: u32 = 0x400;
    let install = executable
        .parent()
        .filter(|directory| directory.is_absolute())
        .ok_or_else(|| "native HTTP service install location must be absolute".to_owned())?;
    let root = trusted_resource_root(&install.join("resources"))?;
    for directory in [install, root.as_path()] {
        let metadata = fs::symlink_metadata(directory)
            .map_err(|_| "native HTTP service install payload is missing".to_owned())?;
        if !metadata.is_dir() || metadata.file_attributes() & REPARSE_POINT != 0 {
            return Err("native HTTP service install payload is redirected".into());
        }
    }
    Ok(root)
}

/// Resolve only the app-private bundle resource folder next to our
/// executable. No caller-provided path, system Node or user asset fallback.
#[cfg(target_os = "macos")]
pub fn macos_installed_resource_root() -> Result<PathBuf, String> {
    let executable = std::env::current_exe()
        .map_err(|_| "native HTTP service executable location is unavailable".to_owned())?;
    macos_resource_root_for(&executable)
}

#[cfg(target_os = "macos")]
fn macos_resource_root_for(executable: &Path) -> Result<PathBuf, String> {
    let macos = executable
        .parent()
        .filter(|directory| directory.is_absolute() && directory.ends_with("Contents/MacOS"))
        .ok_or_else(|| "native HTTP service requires a macOS app bundle".to_owned())?;
    let contents = macos.parent().expect("Contents/MacOS has a parent");
    let bundle = contents.parent().expect("absolute Contents has a parent");
    let resources = contents.join("Resources");
    let root = trusted_resource_root(&resources.join("relai-service"))?;
    for directory in [bundle, contents, macos, resources.as_path(), root.as_path()] {
        let metadata = fs::symlink_metadata(directory)
            .map_err(|_| "native HTTP service bundle payload is missing".to_owned())?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err("native HTTP service bundle payload is redirected".into());
        }
    }
    Ok(root)
}

#[cfg(all(target_os = "linux", not(feature = "linux-appimage")))]
fn ordinary_debian_default_setup(
    resource_root: &Path,
    source: &ConfigLocation,
    state: &Path,
    config: &Path,
) -> bool {
    // The installed owner already matched current_exe to this package root.
    // A default-looking config name alone does not select Debian setup.
    resource_root == Path::new(LINUX_RELEASE_RESOURCE_ROOT)
        && state == source.home().join(".rel-ai-mcp")
        && config == state.join("config.json")
}

#[derive(Clone)]
pub struct ServiceResources {
    command: NodeServiceCommand,
    config_path: PathBuf,
    state_dir: PathBuf,
    #[cfg(all(target_os = "linux", not(feature = "linux-appimage")))]
    ordinary_debian_default_setup: bool,
    options: ServiceLaunchOptions,
}

impl ServiceResources {
    /// Resolve only the fixed package layout. `Ok(None)` is an unpackaged
    /// development build. Any partial payload is an error, never a PATH or
    /// Electron fallback.
    pub fn from_package(
        resource_root: &Path,
        source: &ConfigLocation,
    ) -> Result<Option<Self>, String> {
        if !resource_root.is_absolute() || !resource_root.exists() {
            return Ok(None);
        }
        let node_root = resource_root.join(NODE_DIRECTORY);
        let node = node_root.join(if cfg!(windows) {
            NODE_WINDOWS
        } else {
            NODE_UNIX
        });
        let entry = service_entry(resource_root);
        let receipt = resource_root.join(SERVICE_RECEIPT);
        let node_root_present = node_root.exists();
        let entry_present = entry.exists();
        let receipt_present = receipt.exists();
        if !node_root_present && !entry_present && !receipt_present {
            return Ok(None);
        }
        if !node_root_present || !entry_present || !receipt_present {
            return Err("native HTTP service package payload is incomplete".into());
        }
        let receipt_metadata = fs::symlink_metadata(&receipt)
            .map_err(|_| "native HTTP service package receipt is unavailable".to_owned())?;
        if !receipt_metadata.is_file() || receipt_metadata.file_type().is_symlink() {
            return Err("native HTTP service package receipt is not a regular file".into());
        }
        if fs::read_to_string(&receipt)
            .map_err(|_| "native HTTP service package receipt is unavailable".to_owned())?
            .trim()
            .is_empty()
        {
            return Err("native HTTP service package receipt is empty".into());
        }
        let state_dir = source
            .state_override()
            .map(PathBuf::from)
            .unwrap_or_else(|| source.home().join(".rel-ai-mcp"));
        let state_dir = if state_dir.is_absolute() {
            lexical_absolute(&state_dir)
        } else {
            lexical_absolute(&source.cwd().join(state_dir))
        };
        let config_path = source.absolute_path().to_path_buf();
        #[cfg(all(target_os = "linux", not(feature = "linux-appimage")))]
        let ordinary_debian_default_setup =
            ordinary_debian_default_setup(resource_root, source, &state_dir, &config_path);
        let command =
            NodeServiceCommand::from_trusted_paths(node, entry, resource_root.to_path_buf())?;
        #[cfg(target_os = "macos")]
        let command = command.with_macos_profile(source);
        Ok(Some(Self {
            command,
            config_path,
            state_dir,
            #[cfg(all(target_os = "linux", not(feature = "linux-appimage")))]
            ordinary_debian_default_setup,
            options: ServiceLaunchOptions::default(),
        }))
    }

    /// A first-run installation may have the service payload before the user
    /// has configured its bearer credentials.  Keep that case on the
    /// harmless dashboard/setup path; malformed or redirected credential
    /// locations still fail closed instead of being treated as unconfigured.
    pub fn authentication_configured(&self) -> Result<bool, String> {
        match relai_mcp::desktop_service::validate_saved_auth(&self.state_dir) {
            Ok(()) => Ok(true),
            Err(error)
                if error == "HTTP service state directory is unavailable"
                    || error == "HTTP service credentials are unavailable"
                    || error == "HTTP service bearer credentials are not configured" =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    /// Decide whether a saved installation may be reused without allowing the
    /// Node entry point's normal `ensureConfig()` migration path to rewrite
    /// anything. Missing or legacy state is deliberately reported as
    /// unconfigured so the pristine-only setup path can reject its existing
    /// files instead of overwriting them.
    pub fn reusable_authentication_configured(&self) -> Result<bool, String> {
        if !self.authentication_configured()? {
            return Ok(false);
        }
        let metadata = match fs::symlink_metadata(&self.config_path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(_) => return Err("HTTP service configuration is unavailable".into()),
        };
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Ok(false);
        }
        let contents = match fs::read(&self.config_path) {
            Ok(contents) => contents,
            Err(_) => return Err("HTTP service configuration is unavailable".into()),
        };
        let config: Value = match serde_json::from_slice(&contents) {
            Ok(config) => config,
            Err(_) => return Ok(false),
        };
        Ok(config.is_object() && config.get("version").and_then(|v| v.as_u64()) == Some(7))
    }
}

pub struct NativeServiceOwner {
    active: Mutex<Option<ServiceSupervisor>>,
    operation: Mutex<()>,
    shutting_down: AtomicBool,
}

impl NativeServiceOwner {
    pub const fn new() -> Self {
        Self {
            active: Mutex::new(None),
            operation: Mutex::new(()),
            shutting_down: AtomicBool::new(false),
        }
    }

    pub fn start(&self, resources: ServiceResources) -> Result<ServiceStatus, String> {
        let _operation = self
            .operation
            .lock()
            .map_err(|_| "native HTTP service owner is unavailable".to_owned())?;
        self.start_locked(resources)
    }

    fn start_locked(&self, resources: ServiceResources) -> Result<ServiceStatus, String> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err("native HTTP service owner is shutting down".into());
        }
        let mut active = self
            .active
            .lock()
            .map_err(|_| "native HTTP service owner is unavailable".to_owned())?;
        if let Some(current) = active.as_mut() {
            let status = current.status();
            if status.state == ServiceState::Running {
                return Ok(status);
            }
            if status.state == ServiceState::Unavailable {
                return Err(
                    "previous native HTTP service is unavailable after an unclean stop".into(),
                );
            }
            // Never discard a failed predecessor: a later Start must not
            // interpret its absence as permission to replace the owner.
            if !current.stop().clean {
                return Err("previous native HTTP service did not stop cleanly".into());
            }
            let _ = active.take();
        }
        let mut supervisor = ServiceSupervisor::start_with_options(
            resources.command,
            &resources.config_path,
            &resources.state_dir,
            resources.options,
        )?;
        let status = supervisor.status();
        *active = Some(supervisor);
        Ok(status)
    }

    /// Start the existing local service after a user-initiated request. A
    /// saved bearer credential is reused in place; no config, credential or
    /// connector-profile file is rewritten. Linux, macOS, and the default
    /// Windows packaged build use the native first-run transaction when the
    /// profile is pristine; unsupported/dev Windows builds keep their existing
    /// saved-profile-only behavior.
    pub fn start_local(&self, resources: &ServiceResources) -> Result<ServiceStatus, String> {
        let _operation = self
            .operation
            .lock()
            .map_err(|_| "native HTTP service owner is unavailable".to_owned())?;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err("native HTTP service owner is shutting down".into());
        }
        match self.status().state {
            ServiceState::Stopped => {}
            ServiceState::Running => return Err("native HTTP service is already running".into()),
            ServiceState::Starting => return Err("native HTTP service is starting".into()),
            ServiceState::Unavailable => {
                return Err(
                    "previous native HTTP service is unavailable after an unclean stop".into(),
                );
            }
        }
        match resources.reusable_authentication_configured() {
            Ok(true) => self.start_locked(resources.clone()),
            Ok(false) => {
                #[cfg(any(
                    target_os = "linux",
                    target_os = "macos",
                    all(windows, feature = "windows-local-setup")
                ))]
                {
                    self.initialize_local_locked(resources)
                }
                #[cfg(not(any(
                    target_os = "linux",
                    target_os = "macos",
                    all(windows, feature = "windows-local-setup")
                )))]
                {
                    Err(
                        "Native local service requires a valid saved profile on this platform."
                            .into(),
                    )
                }
            }
            Err(_) => {
                #[cfg(any(
                    target_os = "linux",
                    target_os = "macos",
                    all(windows, feature = "windows-local-setup")
                ))]
                {
                    Err(LOCAL_SETUP_RECOVERY.into())
                }
                #[cfg(not(any(
                    target_os = "linux",
                    target_os = "macos",
                    all(windows, feature = "windows-local-setup")
                )))]
                {
                    Err(
                        "Native local service requires a valid saved profile on this platform."
                            .into(),
                    )
                }
            }
        }
    }

    /// Bootstrap a private pristine profile only on explicit user action.
    /// macOS and Debian own the initial pair in Rust. The independently
    /// gated AppImage still uses the packaged initializer. Verify before and after
    /// authenticated startup, then publish the stock connector profile.
    /// After initialization hands the pair off, later failures stop the owner
    /// where applicable but never delete the files or silently repair a profile.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn initialize_local_locked(
        &self,
        resources: &ServiceResources,
    ) -> Result<ServiceStatus, String> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err("native HTTP service owner is shutting down".into());
        }
        if self.status().state != ServiceState::Stopped {
            return Err("native HTTP service is not in a stopped first-run state".into());
        }
        #[cfg(any(
            target_os = "macos",
            all(target_os = "linux", not(feature = "linux-appimage"))
        ))]
        let verify_initial_files = {
            #[cfg(target_os = "macos")]
            let setup = unix_local_setup::initialize;
            #[cfg(target_os = "linux")]
            let setup = if resources.ordinary_debian_default_setup {
                unix_local_setup::initialize_debian
            } else {
                unix_local_setup::initialize
            };
            let receipt = setup(&resources.config_path, &resources.state_dir)
                .map_err(|_| LOCAL_SETUP_RECOVERY.to_owned())?;
            move || receipt.verify()
        };
        #[cfg(all(target_os = "linux", feature = "linux-appimage"))]
        let verify_initial_files = {
            let receipt = resources
                .command
                .initialize_local(&resources.config_path, &resources.state_dir)
                .map_err(|_| LOCAL_SETUP_RECOVERY.to_owned())?;
            let credentials_path = resources.state_dir.join(".env");
            let created_files = [
                created_file_from_receipt(&resources.config_path, &receipt.files.config)
                    .map_err(|_| LOCAL_SETUP_RECOVERY.to_owned())?,
                created_file_from_receipt(&credentials_path, &receipt.files.credentials)
                    .map_err(|_| LOCAL_SETUP_RECOVERY.to_owned())?,
            ];
            move || verify_created_files(&created_files)
        };
        verify_initial_files().map_err(|_| LOCAL_SETUP_RECOVERY.to_owned())?;

        let status = match self.start_locked(resources.clone()) {
            Ok(status) if status.state == ServiceState::Running && status.port.is_some() => status,
            Ok(_) => {
                let _ = self.stop_locked();
                return Err(LOCAL_SETUP_RECOVERY.into());
            }
            Err(_) => return Err(LOCAL_SETUP_RECOVERY.into()),
        };
        if verify_initial_files().is_err() {
            let _ = self.stop_locked();
            return Err(LOCAL_SETUP_RECOVERY.into());
        }
        write_connection_profile(
            &resources.state_dir,
            &resources.config_path,
            status.port.expect("running service has a port"),
        )
        .map_err(|error| {
            let _ = self.stop_locked();
            let _ = error;
            LOCAL_SETUP_RECOVERY.to_owned()
        })?;
        #[cfg(any(
            target_os = "macos",
            all(target_os = "linux", not(feature = "linux-appimage"))
        ))]
        let _ = writeln!(
            std::io::stderr().lock(),
            "[relai-desktop] pristine local setup committed by Rust"
        );
        Ok(status)
    }

    /// Windows setup is native and never invokes the POSIX-only
    /// `--initialize-local` entry point. The Rust owner writes the same stock
    /// config/credential/profile contract with an explicit creation-time DACL,
    /// then starts the real packaged Node service and verifies the files again
    /// before returning a running status.
    #[cfg(all(windows, feature = "windows-local-setup"))]
    fn initialize_local_locked(
        &self,
        resources: &ServiceResources,
    ) -> Result<ServiceStatus, String> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err("native HTTP service owner is shutting down".into());
        }
        if self.status().state != ServiceState::Stopped {
            return Err("native HTTP service is not in a stopped first-run state".into());
        }
        let receipt = windows_local_setup::initialize(&resources.config_path, &resources.state_dir)
            .map_err(|_| LOCAL_SETUP_RECOVERY.to_owned())?;
        windows_local_setup::verify_initial_files(&receipt)
            .map_err(|_| LOCAL_SETUP_RECOVERY.to_owned())?;

        let status = match self.start_locked(resources.clone()) {
            Ok(status) if status.state == ServiceState::Running && status.port.is_some() => status,
            Ok(_) => {
                let _ = self.stop_locked();
                return Err(LOCAL_SETUP_RECOVERY.into());
            }
            Err(_) => return Err(LOCAL_SETUP_RECOVERY.into()),
        };
        if windows_local_setup::verify_initial_files(&receipt).is_err() {
            let _ = self.stop_locked();
            return Err(LOCAL_SETUP_RECOVERY.into());
        }
        windows_local_setup::write_connection_profile(
            &receipt,
            status.port.expect("running service has a port"),
        )
        .map_err(|_| {
            let _ = self.stop_locked();
            LOCAL_SETUP_RECOVERY.to_owned()
        })?;
        Ok(status)
    }

    pub fn stop(&self) -> ServiceStopResult {
        let Ok(_operation) = self.operation.lock() else {
            return ServiceStopResult {
                clean: false,
                forced: false,
                orphaned: true,
                exit_code: None,
                signaled: false,
            };
        };
        self.stop_locked()
    }

    /// Stop only an owned running service. The state check and stop are kept
    /// under the same owner operation gate so two renderer requests cannot
    /// compete, and a stopped/unavailable owner cannot be mistaken for a
    /// successful action.
    pub fn stop_local(&self) -> Result<(), String> {
        let _operation = self
            .operation
            .lock()
            .map_err(|_| "native HTTP service owner is unavailable".to_owned())?;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err("native HTTP service owner is shutting down".into());
        }
        if self.status().state != ServiceState::Running {
            return Err("native HTTP service is not running".into());
        }
        let stopped = self.stop_locked();
        if stopped.clean && self.status().state == ServiceState::Stopped {
            Ok(())
        } else {
            Err("native HTTP service did not stop cleanly".into())
        }
    }

    /// Only the approved desktop close path may call this. A successful
    /// drain seals the original owner against Start before any exit handoff.
    #[cfg(all(windows, feature = "windows-native-effects"))]
    pub(super) fn drain_for_restart(
        &self,
        resources: &ServiceResources,
    ) -> relai_mcp::desktop_service::ServiceIdleDrain {
        use relai_mcp::desktop_service::ServiceIdleDrain;
        let Ok(_operation) = self.operation.lock() else {
            return ServiceIdleDrain::Unavailable;
        };
        if self.shutting_down.load(Ordering::Acquire) {
            return ServiceIdleDrain::Unavailable;
        }
        let Ok(mut active) = self.active.lock() else {
            return ServiceIdleDrain::Unavailable;
        };
        let Some(supervisor) = active.as_mut() else {
            return ServiceIdleDrain::Unavailable;
        };
        let drained = supervisor.drain_idle(&resources.state_dir);
        if drained == ServiceIdleDrain::Drained {
            self.shutting_down.store(true, Ordering::Release);
            let _ = active.take();
        }
        drained
    }

    fn stop_locked(&self) -> ServiceStopResult {
        let Ok(mut active) = self.active.lock() else {
            return ServiceStopResult {
                clean: false,
                forced: false,
                orphaned: true,
                exit_code: None,
                signaled: false,
            };
        };
        let Some(service) = active.as_mut() else {
            return ServiceStopResult {
                clean: true,
                forced: false,
                orphaned: false,
                exit_code: None,
                signaled: false,
            };
        };
        let result = service.stop();
        // Keep the supervisor after an unclean stop so status remains
        // `unavailable` and a subsequent Start cannot spawn a second owner.
        if result.clean {
            let _ = active.take();
        }
        result
    }

    /// Mark the owner closed before stopping it. Future command calls fail
    /// before they can spawn the packaged process, including a command racing
    /// with Tauri's final Exit event.
    pub fn close(&self) -> ServiceStopResult {
        self.shutting_down.store(true, Ordering::Release);
        self.stop()
    }

    pub fn status(&self) -> ServiceStatus {
        match self.active.lock() {
            Ok(mut active) => {
                active
                    .as_mut()
                    .map(ServiceSupervisor::status)
                    .unwrap_or(ServiceStatus {
                        state: ServiceState::Stopped,
                        port: None,
                    })
            }
            Err(_) => ServiceStatus {
                state: ServiceState::Unavailable,
                port: None,
            },
        }
    }
}

impl Default for NativeServiceOwner {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for NativeServiceOwner {
    fn drop(&mut self) {
        self.close();
    }
}

#[derive(Debug)]
#[cfg(all(target_os = "linux", feature = "linux-appimage"))]
struct CreatedFile {
    device: u64,
    inode: u64,
    path: PathBuf,
}

#[cfg(all(target_os = "linux", feature = "linux-appimage"))]
fn created_file_from_receipt(
    path: &Path,
    identity: &LocalSetupFileIdentity,
) -> Result<CreatedFile, String> {
    if !path.is_absolute() {
        return Err("native HTTP service setup state path is not absolute".into());
    }
    let device = identity
        .device
        .parse()
        .map_err(|_| "native HTTP service setup receipt was invalid".to_owned())?;
    let inode = identity
        .inode
        .parse()
        .map_err(|_| "native HTTP service setup receipt was invalid".to_owned())?;
    Ok(CreatedFile {
        device,
        inode,
        path: path.to_path_buf(),
    })
}

#[cfg(all(target_os = "linux", feature = "linux-appimage"))]
fn verify_created_files(files: &[CreatedFile]) -> Result<(), String> {
    for file in files {
        let metadata = fs::symlink_metadata(&file.path)
            .map_err(|_| "native HTTP service setup state changed".to_owned())?;
        if !metadata.is_file()
            || metadata.file_type().is_symlink()
            || metadata.dev() != file.device
            || metadata.ino() != file.inode
        {
            return Err("native HTTP service setup state changed".into());
        }
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn write_connection_profile(state_dir: &Path, config_path: &Path, port: u16) -> Result<(), String> {
    let directory = fs::symlink_metadata(state_dir)
        .map_err(|_| "native HTTP service state directory is unavailable".to_owned())?;
    if !directory.is_dir() || directory.file_type().is_symlink() {
        return Err("native HTTP service state directory is not trusted".into());
    }
    let target = state_dir.join("connection.json");
    if fs::symlink_metadata(&target).is_ok()
        || fs::symlink_metadata(target.with_extension("json.bak")).is_ok()
    {
        return Err("native HTTP connector profile already exists".into());
    }
    let mut contents = serde_json::to_vec_pretty(&json!({
        "host": "127.0.0.1",
        "port": port,
        "tunnelId": "",
        "tunnelProvider": "openai-secure-mcp",
        "configPath": config_path.to_string_lossy(),
    }))
    .map_err(|_| "native HTTP connector profile could not be encoded".to_owned())?;
    contents.push(b'\n');
    create_exclusive_file(&target, &contents)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn create_exclusive_file(path: &Path, contents: &[u8]) -> Result<(), String> {
    let directory = path
        .parent()
        .ok_or_else(|| "native HTTP connector profile has no parent directory".to_owned())?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "native HTTP connector profile clock is unavailable".to_owned())?
        .as_nanos();
    let mut temporary = None;
    let mut file = None;
    for attempt in 0..64_u32 {
        let candidate = directory.join(format!(
            ".relai-native-setup-{}-{nonce}-{attempt}.tmp",
            std::process::id()
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&candidate)
        {
            Ok(opened) => {
                temporary = Some(candidate);
                file = Some(opened);
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err("native HTTP connector profile could not be staged".into()),
        }
    }
    let temporary =
        temporary.ok_or_else(|| "native HTTP connector profile staging is busy".to_owned())?;
    let mut file = file.expect("temporary file and handle are created together");
    if file.write_all(contents).is_err() || file.sync_all().is_err() {
        drop(file);
        let _ = fs::remove_file(&temporary);
        return Err("native HTTP connector profile could not be persisted".into());
    }
    drop(file);
    if fs::hard_link(&temporary, path).is_err() {
        let _ = fs::remove_file(&temporary);
        return Err("native HTTP connector profile already exists".into());
    }
    if fs::metadata(path).is_err() {
        let _ = fs::remove_file(&temporary);
        // Do not unlink an entry we cannot prove belongs to this transaction.
        // The caller can safely retry the verified pair.
        return Err("native HTTP connector profile could not be verified".into());
    }
    if fs::remove_file(&temporary).is_err() {
        return Err("native HTTP connector profile temporary state could not be removed".into());
    }
    if File::open(directory)
        .and_then(|directory| directory.sync_all())
        .is_err()
    {
        return Err("native HTTP connector profile directory could not be synced".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    #[cfg(windows)]
    #[test]
    fn windows_resource_root_is_only_the_executable_sibling() {
        let directory = tempfile::tempdir().unwrap();
        let executable = directory.path().join("relai-desktop.exe");
        assert!(windows_resource_root_for(Path::new("relai-desktop.exe")).is_err());
        assert!(windows_resource_root_for(&executable).is_err());
        let resources = directory.path().join("resources");
        fs::write(&resources, b"not a package directory").unwrap();
        assert!(windows_resource_root_for(&executable).is_err());
        fs::remove_file(&resources).unwrap();
        fs::create_dir(&resources).unwrap();
        assert_eq!(windows_resource_root_for(&executable).unwrap(), resources);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_resource_root_is_only_the_app_private_bundle_folder() {
        let directory = tempfile::tempdir().unwrap();
        let bundle = directory.path().join("Rel.AI MCP.app/Contents");
        let macos = bundle.join("MacOS");
        fs::create_dir_all(&macos).unwrap();
        let executable = macos.join("relai-desktop");
        let root = bundle.join("Resources/relai-service");
        assert!(macos_resource_root_for(Path::new("relai-desktop")).is_err());
        assert!(macos_resource_root_for(&executable).is_err());
        fs::create_dir_all(&root).unwrap();
        assert_eq!(macos_resource_root_for(&executable).unwrap(), root);
        fs::remove_dir(&root).unwrap();
        std::os::unix::fs::symlink(directory.path(), &root).unwrap();
        assert!(macos_resource_root_for(&executable).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_release_and_candidate_use_separate_fixed_roots() {
        assert_eq!(
            linux_resource_root_for(Path::new("/usr/bin/rel-ai-mcp")).unwrap(),
            Path::new(LINUX_RELEASE_RESOURCE_ROOT)
        );
        assert_eq!(
            linux_resource_root_for(Path::new("/usr/bin/relai-desktop")).unwrap(),
            Path::new(LINUX_RESOURCE_ROOT)
        );
        for unexpected in [
            "/tmp/rel-ai-mcp",
            "/usr/local/bin/relai-desktop",
            "rel-ai-mcp",
        ] {
            assert!(linux_resource_root_for(Path::new(unexpected)).is_err());
        }
    }

    #[test]
    fn exact_payload_is_required_without_path_fallback() {
        let fixture = tempfile::tempdir().unwrap();
        // macOS TMPDIR can spell the same path through /var. Package
        // admission deliberately rejects alias paths, so use the real fixture.
        let root = fixture.path().canonicalize().unwrap();
        let source = ConfigLocation::from_parts(
            root.clone(),
            root.clone(),
            Some(OsString::from("config.json")),
            None,
        )
        .unwrap();
        assert!(
            ServiceResources::from_package(&root, &source)
                .unwrap()
                .is_none()
        );
        fs::create_dir(root.join(NODE_DIRECTORY)).unwrap();
        assert!(ServiceResources::from_package(&root, &source).is_err());
        let node_name = if cfg!(windows) {
            NODE_WINDOWS
        } else {
            NODE_UNIX
        };
        let node_path = root.join(NODE_DIRECTORY).join(node_name);
        fs::write(&node_path, b"node").unwrap();
        #[cfg(unix)]
        fs::set_permissions(&node_path, fs::Permissions::from_mode(0o700)).unwrap();
        fs::create_dir(root.join("bin")).unwrap();
        fs::write(service_entry(&root), b"entry").unwrap();
        fs::write(root.join(SERVICE_RECEIPT), b"{}\n").unwrap();
        let resources = ServiceResources::from_package(&root, &source)
            .unwrap()
            .expect("complete package payload must resolve");
        assert!(!resources.authentication_configured().unwrap());
    }

    #[cfg(all(target_os = "linux", not(feature = "linux-appimage")))]
    #[test]
    fn ordinary_debian_setup_requires_the_release_root_and_default_profile_pair() {
        let home = PathBuf::from("/synthetic-home");
        let source = ConfigLocation::from_parts(home.clone(), home.clone(), None, None).unwrap();
        let state = home.join(".rel-ai-mcp");
        let config = source.absolute_path();
        let release = Path::new(LINUX_RELEASE_RESOURCE_ROOT);
        assert!(ordinary_debian_default_setup(
            release, &source, &state, config
        ));
        let candidate = Path::new(LINUX_RESOURCE_ROOT);
        assert!(!ordinary_debian_default_setup(
            candidate, &source, &state, config
        ));
        assert!(!ordinary_debian_default_setup(
            &home, &source, &state, config
        ));
        let custom = home.join("custom-state");
        assert!(!ordinary_debian_default_setup(
            release,
            &source,
            &custom,
            &custom.join("config.json")
        ));
        assert!(!ordinary_debian_default_setup(
            release,
            &source,
            &state,
            &state.join("custom.json")
        ));
        assert!(!ordinary_debian_default_setup(
            release,
            &source,
            &state,
            &custom.join("config.json")
        ));
    }

    #[test]
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    fn reusable_saved_auth_accepts_legacy_nonsecret_config_mode() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let state = root.join("state");
        fs::create_dir(&state).unwrap();
        #[cfg(unix)]
        fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
        let config = state.join("config.json");
        fs::write(
            &config,
            br#"{"version":7,"stateDir":"state","workspaces":{}}"#,
        )
        .unwrap();
        #[cfg(unix)]
        fs::set_permissions(&config, fs::Permissions::from_mode(0o644)).unwrap();
        let credentials = state.join(".env");
        fs::write(&credentials, b"REL_AI_MCP_TOKEN=legacy-mode-token\n").unwrap();
        #[cfg(unix)]
        fs::set_permissions(&credentials, fs::Permissions::from_mode(0o600)).unwrap();
        let entry = root.join("entry.js");
        fs::write(&entry, b"fixture").unwrap();
        // Validation never launches this executable. Use a private regular
        // fixture, not the host's /bin/sh (which can be a redirected symlink).
        let node = root.join("node");
        fs::write(&node, b"fixture").unwrap();
        #[cfg(unix)]
        fs::set_permissions(&node, fs::Permissions::from_mode(0o700)).unwrap();
        let command = NodeServiceCommand::from_trusted_paths(node, entry, &root).unwrap();
        let resources = ServiceResources {
            command,
            config_path: config.clone(),
            state_dir: state,
            #[cfg(all(target_os = "linux", not(feature = "linux-appimage")))]
            ordinary_debian_default_setup: false,
            options: ServiceLaunchOptions::default(),
        };
        let before = fs::read(&config).unwrap();
        assert!(resources.reusable_authentication_configured().unwrap());
        assert_eq!(fs::read(&config).unwrap(), before);

        fs::write(&config, b"not-json").unwrap();
        assert!(!resources.reusable_authentication_configured().unwrap());
    }

    #[test]
    #[ignore = "requires the exact staged native package resource root"]
    fn native_tauri_owner_runs_and_stops_the_staged_http_cli() {
        use std::net::TcpListener;

        let package = std::env::var_os("RELAI_TEST_PACKAGE_ROOT")
            .expect("RELAI_TEST_PACKAGE_ROOT must name an installed native resource root");
        let package =
            trusted_resource_root(&PathBuf::from(package).canonicalize().unwrap()).unwrap();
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
        fs::write(&env_file, b"REL_AI_MCP_TOKEN=staged-owner-test-token\n").unwrap();
        #[cfg(unix)]
        fs::set_permissions(&env_file, fs::Permissions::from_mode(0o600)).unwrap();
        let source = ConfigLocation::from_parts(
            state.clone(),
            state.clone(),
            Some(config.clone().into_os_string()),
            Some(state.clone().into_os_string()),
        )
        .unwrap();
        let mut resources = ServiceResources::from_package(&package, &source)
            .unwrap()
            .expect("staged package payload must resolve");
        let probe = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        resources.options.port = Some(probe.local_addr().unwrap().port());
        drop(probe);
        let owner = NativeServiceOwner::new();
        let status = owner.start(resources).unwrap();
        let port = status
            .port
            .expect("owner must report the bound service port");
        let stopped = owner.stop();
        assert!(
            stopped.clean,
            "staged service stop was not clean: {stopped:?}"
        );
        assert!(TcpListener::bind(("127.0.0.1", port)).is_ok());
    }
}
