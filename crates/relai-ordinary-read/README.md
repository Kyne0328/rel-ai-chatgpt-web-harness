# Ordinary workspace reads

This crate owns UTF-8 line selection, bounds, and content receipts for
ordinary text reads. The staged Rust service uses its decoder. The
Linux x64 npm candidate can also use the fixed `relai-mcp-read` helper:
the existing local stdio host authorizes the workspace and passes one
already-opened read-only descriptor. The helper accepts no file paths.

The installed path applies only to one ordinary file in the configured primary
workspace, with at most eight portable relative path components and an
explicit bounded line range and `guidanceMode: "none"`, or a whole file
that fits the effective read budget and the 16 KiB native limit. Whole
reads retain the requested guidance, including the default. The host does not
retry a failed native read with JavaScript. The host will not hand off
files reached through symlinks or mount changes. Other forms, including HTTP,
stay with their existing owner. This is not full `relai_read` migration.

To build a local npm candidate from the repository root on Linux x64:

    node scripts/pack-plugin.mjs --native-read-toolchain-bin /absolute/rust-1.95/bin

Omit the flag for the existing JavaScript-only package.

The npm packer compiles the project-owned Node runtime to JavaScript in its
private staging directory. The source checkout and Electron packaging are
unchanged.
