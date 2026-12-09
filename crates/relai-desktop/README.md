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

The native Projects page reads the project summary and configuration health
through the in-process `relai-mcp` backend. It owns the selected config location
from startup until shutdown. The summary returns display names, an omission count
and saved file-access status together with the Doctor state and workspace
count, all from one primary-configuration observation. The command
accepts no path and does not fall back to Electron. Privacy reads
and opening an explicitly selected project folder use the same backend. On
Windows the configuration must be on owner-controlled local NTFS.

The shipping Electron dashboard still provides project editing and the full
workspace state. The embedded service does not listen for MCP clients or start
a tunnel.

This crate does not change the existing installed application, updater, or
package defaults. To verify the native window, use the branch-only native
desktop workflow. Its smoke executable uses a disposable configuration and
requires the real dashboard to display the native result and close normally.
