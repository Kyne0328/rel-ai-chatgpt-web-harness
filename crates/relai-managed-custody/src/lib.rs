//! Linux managed repository custody for existing private startup roles.
//! No producer, listener, caller-chosen filesystem root, or mutation writer.
#[cfg(target_os = "linux")]
pub mod offer;
#[cfg(target_os = "linux")]
pub mod scope;
