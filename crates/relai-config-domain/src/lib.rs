//! Rel.AI configuration normalization, local path rules and Unix read-only Doctor.
//! No service, runtime, workspace mutation or backup-recovery dependency.
pub mod config;
mod paths;
mod time;
pub use paths::{alias_sort, lexical_absolute, workspace_root};
pub use time::epoch_millis;

#[cfg(unix)]
pub use time::iso_now;

#[cfg(unix)]
mod location;
#[cfg(unix)]
pub use location::{ConfigLocation, legacy_version};

#[cfg(unix)]
pub mod storage;
