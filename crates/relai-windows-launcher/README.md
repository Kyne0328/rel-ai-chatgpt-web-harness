# Installed Windows desktop bootstrap

This crate is the fixed process owner for the ordinary Windows installed app.
It is not part of the portable or development path. The installed archive
must put its native binary at the existing `Rel.AI MCP.exe` entry point,
after measuring the final untouched Electron payload at the fixed same-root
`Rel.AI MCP Electron.exe`. The build must provide the exact
`RELAI_WINDOWS_BOOTSTRAP_PACKAGE_VERSION`,
`RELAI_WINDOWS_BOOTSTRAP_ELECTRON_BYTES` and
`RELAI_WINDOWS_BOOTSTRAP_ELECTRON_SHA256` compile-time values. A build
without these values refuses to launch. The standard Electron resources
directory remains adjacent to both executables.

The native owner checks both of the existing same-ID NSIS registry entries
against its held installation root, takes a no-write/no-delete image pin, and
creates only the pinned Electron member, suspended. It retains and reconciles
the actual kernel process before resume. It duplicates each expected standard
pipe endpoint from the suspended child’s own handle table and compares its
kernel object and server PID to the originals. This proves launch-side handle
custody only. Its initial private startup frame is diagnostic evidence, not an
Observe, Work or IPC admission and not independent launcher proof for Electron. This
crate accepts no action frames and does not enable any native Observe provider.
It does not put Electron in a kill-on-close Job; the existing updater must
continue after the application exits. Future Observe effects use the separate
fixed native Job custody.

The startup modes are no arguments, `--background`, or the existing installer
`--updated` continuation. Modes are never proof of installed origin. Failure
returns 78 and a fixed redacted stderr marker when a stderr handle is available.
