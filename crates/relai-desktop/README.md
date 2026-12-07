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

The Projects page uses a typed, read-only Rust command for configuration
health. It does not expose project names, paths, credentials, or a generic
command interface. Pages that require more of the backend are not connected.
Windows uses the same read-only health result for user-controlled local NTFS
configuration and refuses redirected or unsafe locations.

This crate does not change the existing installed application, updater, or
package defaults. To verify the native window, use the branch-only native
desktop workflow. Its smoke executable uses a disposable configuration and
requires the real dashboard to display the native result and close normally.
