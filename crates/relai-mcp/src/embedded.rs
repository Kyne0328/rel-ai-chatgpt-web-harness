//! The owner of the in-process, read-only project catalog used by the desktop.
//! This is not a transport: it cannot mint a Read grant or dispatch tool calls.
mod health;
mod privacy;
#[cfg(feature = "desktop-project-folder")]
mod project_folder;
pub use crate::workspaces::ProjectSummary;
pub(crate) use health::ConfigHealth;
pub use privacy::PrivacyStatus;
pub(crate) use privacy::ProjectFileAccess;
#[cfg(feature = "desktop-project-folder")]
pub use project_folder::ProjectFolderResult;

#[cfg(any(unix, windows))]
pub use supported::{BackendState, EmbeddedBackend};

#[cfg(any(unix, windows))]
mod supported {
    use super::{PrivacyStatus, ProjectSummary};
    #[cfg(feature = "desktop-project-folder")]
    use super::{ProjectFolderResult, project_folder};
    use crate::workspaces::configured_projects;
    use relai_config_domain::ConfigLocation;
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    };

    /// Readiness of this service, not health or existence of the config file.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum BackendState {
        Ready,
        Unavailable,
        Closed,
    }

    pub struct EmbeddedBackend {
        source: Mutex<Option<ConfigLocation>>,
        // Stop admitting requests before waiting for a bounded read to finish.
        closing: AtomicBool,
    }

    impl EmbeddedBackend {
        /// Adopt the location already selected by the application owner. An
        /// invalid selection is unavailable, never retried from ambient state.
        pub fn start(source: Option<ConfigLocation>) -> Self {
            Self {
                source: Mutex::new(source),
                closing: AtomicBool::new(false),
            }
        }

        pub fn state(&self) -> BackendState {
            if self.closing.load(Ordering::Acquire) {
                return BackendState::Closed;
            }
            let source = self.source.lock();
            if self.closing.load(Ordering::Acquire) {
                BackendState::Closed
            } else if source.is_ok_and(|s| s.is_some()) {
                BackendState::Ready
            } else {
                BackendState::Unavailable
            }
        }

        /// Hold the sole owner-selected source for the full read. Close denies
        /// new calls before it drains the lock, including Doctor metadata reads.
        fn with_source<T>(&self, read: impl FnOnce(&ConfigLocation) -> T) -> Option<T> {
            if self.closing.load(Ordering::Acquire) {
                return None;
            }
            let source = self.source.lock().ok()?;
            if self.closing.load(Ordering::Acquire) {
                return None;
            }
            source.as_ref().map(read)
        }

        /// No request arguments: do not accept paths, workspace selectors, or
        /// an identity from the caller. Each call observes the current primary.
        pub fn project_summary(&self) -> ProjectSummary {
            self.with_source(configured_projects)
                .unwrap_or_else(ProjectSummary::unavailable)
        }

        pub fn privacy_status(&self) -> PrivacyStatus {
            self.with_source(|source| PrivacyStatus::read(Some(source)))
                .unwrap_or(PrivacyStatus::Unavailable)
        }

        /// The renderer can select a configured alias, never a path, opener or
        /// program. Closing the embedded backend drains this request too.
        #[cfg(feature = "desktop-project-folder")]
        pub fn open_project_folder(&self, alias: &str) -> ProjectFolderResult {
            self.open_folder_with(alias, project_folder::show)
        }

        #[cfg(feature = "desktop-project-folder")]
        pub(super) fn open_folder_with(
            &self,
            alias: &str,
            open: impl FnOnce(&std::path::Path) -> std::io::Result<()>,
        ) -> ProjectFolderResult {
            if self.closing.load(Ordering::Acquire) {
                return ProjectFolderResult::Unavailable;
            }
            let Ok(source) = self.source.lock() else {
                return ProjectFolderResult::Unavailable;
            };
            if self.closing.load(Ordering::Acquire) {
                return ProjectFolderResult::Unavailable;
            }
            let Some(location) = source.as_ref() else {
                return ProjectFolderResult::Unavailable;
            };
            match location.project_folder_for_desktop(alias) {
                Ok(Some(path)) if open(&path).is_ok() => ProjectFolderResult::Opened,
                Ok(None) => ProjectFolderResult::NotFound,
                _ => ProjectFolderResult::Unavailable,
            }
        }

        /// Stop admission and wait for any read admitted before shutdown. On
        /// return no call holds the source and no new one can acquire it.
        pub fn close(&self) {
            self.closing.store(true, Ordering::Release);
            self.source.lock().unwrap_or_else(|p| p.into_inner()).take();
        }
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos", windows)))]
mod tests {
    use super::*;
    use relai_config_domain::ConfigLocation;
    use serde_json::{json, to_value};
    use std::fs;

    #[test]
    fn startup_failure_is_redacted_and_close_is_terminal() {
        let service = EmbeddedBackend::start(None);
        assert_eq!(service.state(), BackendState::Unavailable);
        let unavailable = json!({"state": "unavailable", "health":{"state":"unavailable","workspaceCount":null},"fileAccess":{"state":"unavailable"},"names": [], "omittedCount": 0});
        assert_eq!(to_value(service.project_summary()).unwrap(), unavailable);
        service.close();
        service.close();
        assert_eq!(service.state(), BackendState::Closed);
        assert_eq!(to_value(service.project_summary()).unwrap(), unavailable);
    }

    #[test]
    #[cfg(feature = "desktop-project-folder")]
    fn open_folder_selects_only_the_named_primary_and_leaks_no_path() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let config = home.join("settings.json");
        let loc = ConfigLocation::from_parts(
            home.clone(),
            home.clone(),
            Some(config.clone().into_os_string()),
            None,
        )
        .unwrap();
        let service = EmbeddedBackend::start(Some(loc));
        let folder = home.join("Folder with spaces");
        let secondary = home.join("never-opened");
        fs::create_dir(&folder).unwrap();
        let bytes = json!({"version":7,"workspaces":{"Demo":{"path":folder,"sourcePaths":[folder,secondary]},"Bad":{"path":config}}}).to_string();
        fs::write(&config, &bytes).unwrap();
        let success = service.open_folder_with("Demo", |actual| {
            assert_eq!(actual, folder);
            Ok(())
        });
        assert_eq!(to_value(success).unwrap(), json!({"state":"opened"}));
        for alias in [
            "Other",
            "demo",
            "source:2",
            "../Demo",
            folder.to_str().unwrap(),
        ] {
            assert_eq!(
                service.open_folder_with(alias, |_| panic!("ungranted folder")),
                ProjectFolderResult::NotFound
            );
        }
        assert_eq!(
            service.open_folder_with("Bad", |_| panic!("file is not a folder")),
            ProjectFolderResult::Unavailable
        );
        assert_eq!(
            service.open_folder_with("Demo", |_| Err(std::io::Error::other("private path"))),
            ProjectFolderResult::Unavailable
        );
        assert_eq!(fs::read_to_string(&config).unwrap(), bytes);
        fs::rename(&config, config.with_extension("bak")).unwrap();
        assert_eq!(
            service.open_folder_with("Demo", |_| panic!("backup must not open")),
            ProjectFolderResult::NotFound
        );
        fs::write(&config, "{").unwrap();
        assert_eq!(
            service.open_folder_with("Demo", |_| panic!("invalid config")),
            ProjectFolderResult::Unavailable
        );
        service.close();
        fs::write(&config, &bytes).unwrap();
        assert_eq!(
            service.open_folder_with("Demo", |_| panic!("closed service")),
            ProjectFolderResult::Unavailable
        );
    }

    #[test]
    fn ready_owner_reads_the_current_primary_and_stops_reading_after_close() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let config = home.join("settings.json");
        let selected = ConfigLocation::from_parts(
            home.clone(),
            home.clone(),
            Some(config.clone().into_os_string()),
            None,
        )
        .unwrap();
        let service = EmbeddedBackend::start(Some(selected));
        let view = || to_value(service.project_summary()).unwrap();
        assert_eq!(service.state(), BackendState::Ready);
        assert_eq!(
            view(),
            json!({"state":"missing","health":{"state":"attention","workspaceCount":0},"fileAccess":{"state":"missing"},"names":[],"omittedCount":0})
        );
        fs::write(&config, "{").unwrap();
        assert_eq!(
            view(),
            json!({"state":"unavailable","health":{"state":"unavailable","workspaceCount":null},"fileAccess":{"state":"unavailable"},"names":[],"omittedCount":0})
        );
        fs::write(
            &config,
            json!({"version":7,"workspaces":{"Demo":{"path":home}}}).to_string(),
        )
        .unwrap();
        assert_eq!(
            view(),
            json!({"state":"ready","health":{"state":"attention","workspaceCount":1},"fileAccess":{"state":"off"},"names":["Demo"],"omittedCount":0})
        );
        service.close();
        assert_eq!(service.state(), BackendState::Closed);
        assert_eq!(
            view(),
            json!({"state":"unavailable","health":{"state":"unavailable","workspaceCount":null},"fileAccess":{"state":"unavailable"},"names":[],"omittedCount":0})
        );
    }
}
