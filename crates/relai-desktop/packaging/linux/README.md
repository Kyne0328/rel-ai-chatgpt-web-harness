# Native Debian candidate

On the `rust-port` branch the desktop packaging workflow builds an **amd64
Ubuntu 24.04 development candidate**. The app identifier stays
`com.relai.mcp`; the temporary Debian package and desktop entry use separate
names so the candidate does not overwrite Electron launcher files. No
installer scripts run, no browser is bundled, and the package depends on the
distribution's WebKitGTK. The existing React dashboard is embedded in the
Rust executable. Node is used only before packaging.

The candidate also installs the headless canonical Rust engine at
`/usr/libexec/relai-mcp-native-cutover/relai-mcp`. Nothing starts it
automatically and no global MCP launcher, default Node route, transport
settings, or grants change. It is a local stdio candidate, not a listener
or a replacement for the installed MCP product. Explicit owner grants
remain necessary for Read.

The gate checks both exact binaries, file list, permissions, system-library
dependencies, archive reproducibility, and absence of the instrumented
binary. It installs only in the hosted test runner. Before the dashboard
launch, the installed stdio binary must expose metadata but deny an
ungranted Read, then serve an exact Read under a separate owner-issued
grant in an isolated synthetic workspace. Both sessions must exit cleanly
at EOF. The desktop then reads one synthetic workspace through the normal
Projects screen and closes via the OS window manager. D-Bus, display, and
app profiles are disposable; no released installer or updater is touched.

This archive is not published by this workflow. Before production release,
resolve full dependency notices, signed distribution, upgrades and legacy
launcher replacement, and qualify all supported platforms.
