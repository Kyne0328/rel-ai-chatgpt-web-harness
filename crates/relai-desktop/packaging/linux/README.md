# Native Debian candidate

On the `rust-port` branch the desktop packaging workflow builds an **amd64
Ubuntu 24.04 development candidate**. The app identifier stays
`com.relai.mcp`; the temporary Debian package and desktop entry use separate
names so the candidate does not overwrite Electron launcher files. No
installer scripts run, no browser is bundled, and the package depends on the
distribution's WebKitGTK. The existing React dashboard is embedded in the
Rust executable. Node is used only before packaging.

The gate checks the exact binary, file list, permissions, system-library
dependencies, archive reproducibility, and absence of the test instrumented
binary. It installs only in the hosted test runner, reads one synthetic
workspace through the normal Projects screen, and closes the unmodified,
installed app through its normal OS window manager. D-Bus, the X11 display,
and the app profile are disposable; no released installer/updater is touched.

This archive is not published by this workflow. Before production release,
resolve full dependency notices, signed distribution, upgrades and legacy
launcher replacement, and qualify all supported platforms.
