//! Owner-scoped Work and retained status. This library opens no listener and
//! is not enabled in the standalone MCP service. The caller must have selected
//! the private state copy and authorized its own transport before dispatch.
mod display;
pub use display::redact_display_text;

pub mod domain;
#[cfg(target_os = "linux")]
pub mod session;
#[cfg(target_os = "linux")]
pub mod wire;
