# Rel.AI native desktop

Build and embed the existing React dashboard:

```sh
npm ci --ignore-scripts
npm run build:frontend
node scripts/prepare-native-dashboard.mjs
cargo +1.95.0 build --locked --release --manifest-path crates/relai-desktop/Cargo.toml
```

Run `crates/relai-desktop/target/release/relai-desktop` (add `.exe` on
Windows). Build-time Node is not required to run the native binary. It
hosts the embedded assets in the system WebView; no local HTTP server,
runtime Node, Electron, or bundled browser serves this window.

The native Projects page requests its bounded project list through a typed
Tauri command backed by the in-process service in `relai-mcp`. The desktop owns
that backend instance, starts it before exposing the dashboard, and closes it
when the application exits. The command accepts no path or grant and returns
only configured display names, a count of omitted names, and a status. A missing
or unreadable configuration is reported to the dashboard instead of falling
back to the desktop or Node. The separate configuration health and privacy
commands remain read-only. Windows still requires user-controlled local NTFS
configuration and refuses redirected or unsafe locations.

Only the read-only Projects list is connected through this backend so far. The
shipping Electron app still provides project editing, selection, and the full
dashboard workspace state. The embedded service does not listen for MCP
clients or start a tunnel.

This crate does not change the existing installed application, updater, or
package defaults. To verify the native window, use the branch-only native
desktop workflow. Its smoke executable uses a disposable configuration and
requires the real dashboard to display the native result and close normally.
