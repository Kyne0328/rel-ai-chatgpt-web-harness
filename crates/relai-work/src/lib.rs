//! Owner-scoped Work and retained status. This library opens no listener and
//! does not start an MCP service. The caller must have selected
//! the private state copy and authorized its own transport before dispatch.
mod display;
pub use display::redact_display_text;

pub mod domain;
pub mod read_authority;
#[cfg(target_os = "linux")]
pub mod session;
#[cfg(target_os = "linux")]
pub mod writer_lifetime;

#[cfg(windows)]
#[path = "writer_lifetime/windows.rs"]
pub mod writer_lifetime;

#[cfg(test)]
mod work_writer_v2_callback_tests;
