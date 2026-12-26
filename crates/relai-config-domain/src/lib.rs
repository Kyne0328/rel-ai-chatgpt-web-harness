//! Rel.AI configuration normalization, local path rules and read-only Doctor.
//! No service, runtime, workspace mutation or backup-recovery dependency.
pub mod config;
mod paths;
mod time;
pub use paths::{alias_sort, lexical_absolute, workspace_root};
pub use time::epoch_millis;
#[cfg(unix)]
pub use time::iso_from_epoch_millis;

#[cfg(any(unix, windows))]
pub const CONFIG_LIMIT: u64 = 16 * 1024 * 1024;

#[cfg(any(unix, windows))]
pub use time::iso_now;

#[cfg(any(unix, windows))]
mod location;
#[cfg(any(unix, windows))]
pub use location::{ConfigLocation, ConfiguredProjectNames, ConfiguredProjectSummary, PrivacyPreferences, legacy_version};
#[cfg(windows)]
pub use location::{PinnedWindowsDirectory, WindowsPortableRestartHold};

#[cfg(unix)]
pub mod storage;
