//! Exact local Edit preparation and durable outcome ownership. No launch,
//! dispatcher, file-writer lease, Git/index selection, or request authority.
pub mod plan;

#[cfg(target_os = "linux")]
pub mod intake;
#[cfg(target_os = "linux")]
pub mod journal;
