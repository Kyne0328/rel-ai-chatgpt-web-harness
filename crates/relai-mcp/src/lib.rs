//! Canonical local MCP service. Read runs against independently issued exact
//! grants. Other families stay with their existing host owners during migration.
mod wire;
pub use wire::*;
#[cfg(any(target_os = "linux", windows))]
mod connection;
pub mod frames;
#[cfg(any(target_os = "linux", windows))]
pub mod owner;
pub mod protocol;
#[cfg(target_os = "linux")]
pub mod snapshot;
pub mod workspace;
pub mod workspaces;
#[cfg(any(target_os = "linux", windows))]
pub use connection::ReadConnection;
