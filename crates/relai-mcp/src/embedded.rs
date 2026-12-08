//! The owner of the in-process, read-only project catalog used by the desktop.
//! This is not a transport: it cannot mint a Read grant or dispatch tool calls.
pub use crate::workspaces::ProjectList;

#[cfg(any(unix, windows))]
pub use supported::{BackendState, EmbeddedBackend};

#[cfg(any(unix, windows))]
mod supported {
    use super::ProjectList;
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

        /// No request arguments: do not accept paths, workspace selectors, or
        /// an identity from the caller. A change to the primary is visible on
        /// the next request; this owner never caches the file or its contents.
        pub fn list_projects(&self) -> ProjectList {
            if self.closing.load(Ordering::Acquire) {
                return ProjectList::unavailable();
            }
            let Ok(source) = self.source.lock() else {
                return ProjectList::unavailable();
            };
            if self.closing.load(Ordering::Acquire) {
                return ProjectList::unavailable();
            }
            source
                .as_ref()
                .map_or_else(ProjectList::unavailable, configured_projects)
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
        let unavailable = json!({"state": "unavailable", "names": [], "omittedCount": 0});
        assert_eq!(to_value(service.list_projects()).unwrap(), unavailable);
        service.close();
        service.close();
        assert_eq!(service.state(), BackendState::Closed);
        assert_eq!(to_value(service.list_projects()).unwrap(), unavailable);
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
        let view = || to_value(service.list_projects()).unwrap();
        assert_eq!(service.state(), BackendState::Ready);
        assert_eq!(
            view(),
            json!({"state":"missing","names":[],"omittedCount":0})
        );
        fs::write(&config, "{").unwrap();
        assert_eq!(
            view(),
            json!({"state":"unavailable","names":[],"omittedCount":0})
        );
        fs::write(
            &config,
            json!({"version":7,"workspaces":{"Demo":{"path":home}}}).to_string(),
        )
        .unwrap();
        assert_eq!(
            view(),
            json!({"state":"ready","names":["Demo"],"omittedCount":0})
        );
        service.close();
        assert_eq!(service.state(), BackendState::Closed);
        assert_eq!(
            view(),
            json!({"state":"unavailable","names":[],"omittedCount":0})
        );
    }
}
