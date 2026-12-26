//! Canonical local MCP service. Read runs against independently issued exact
//! grants. Projectless Work requires its own explicit closed-state copy and
//! never enters the ordinary MCP connection. Other families stay with the host.
mod wire;
mod serial_mcp;
mod ssh_mcp;
pub use wire::*;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
mod connection;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub mod desktop_service;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod unix_local_setup;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub mod desktop_window_session;
#[cfg(all(windows, any(feature = "desktop-tunnel-vault", feature = "desktop-credential-owner")))]
mod desktop_tunnel_key;
#[cfg(all(windows, feature = "desktop-tunnel-vault"))]
pub use desktop_tunnel_key::serve as serve_desktop_tunnel_key;
#[cfg(all(windows, feature = "desktop-credential-owner"))]
pub mod desktop_credential_owner;
pub mod embedded;
pub mod frames;
pub mod http_auth;
pub mod installed_action_protocol;
#[cfg(all(windows, feature = "desktop-computer-observe"))]
pub(crate) mod computer_observe_windows;
#[cfg(all(
    feature = "desktop-computer-observe",
    any(windows, all(test, target_os = "linux"))
))]
pub(crate) mod desktop_clipboard;
#[cfg(any(test, all(windows, feature = "desktop-computer-observe")))]
mod desktop_action_turn;
#[cfg(all(windows, feature = "desktop-computer-observe"))]
mod desktop_native_effect;
#[cfg(all(windows, feature = "desktop-computer-observe"))]
mod desktop_effect_pipe;
#[cfg(all(windows, feature = "desktop-clipboard-launcher-worker"))]
pub use desktop_effect_pipe::{serve_launcher_clipboard_worker, verify_clipboard_launcher};
#[cfg(all(windows, feature = "desktop-native-portable-main"))]
pub use desktop_effect_pipe::NativePortableMain;

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub mod owner;
pub mod protocol;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
// The existing connector imports this name. It is the canonical action itself.
pub use relai_snapshot::action as snapshot;
pub mod workspace;
pub mod workspaces;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub use connection::ReadConnection;

#[cfg(target_os = "linux")]
mod released_search;
#[cfg(target_os = "linux")]
mod released_search_batch;
#[cfg(target_os = "linux")]
mod released_search_casefold;
#[cfg(target_os = "linux")]
mod released_search_context;
#[cfg(target_os = "linux")]
pub mod search;
#[cfg(target_os = "linux")]
pub mod search_context_ranges;
#[cfg(target_os = "linux")]
pub mod search_whole;

#[cfg(target_os = "linux")]
pub mod work;
#[cfg(target_os = "linux")]
pub mod live_read;
#[cfg(target_os = "linux")]
pub mod process_list;
#[cfg(target_os = "linux")]
mod work_result;
#[cfg(target_os = "linux")]
mod work_plan;
#[cfg(target_os = "linux")]
mod work_begin;
#[cfg(target_os = "linux")]
mod work_stop;
#[cfg(target_os = "linux")]
mod work_cancel;
#[cfg(target_os = "linux")]
mod work_finish;
