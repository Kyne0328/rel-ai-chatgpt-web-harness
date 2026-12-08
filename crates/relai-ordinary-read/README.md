# Ordinary workspace reads

This crate owns UTF-8 line selection, bounds, and raw-byte receipts for
ordinary text reads. Explicit-grant Rust callers still use the strict
decoder. The installed Linux x64 package instead uses the installed
decoder for its ordinary one-to-four-file route, preserving the released
UTF-8 replacement and binary-sampling behavior.

The existing stdio and authenticated static-bearer host checks workspace
access and gives the package-pinned helper only admitted read-only
descriptors and display labels. Exact, bounded windows require
`guidanceMode: "none"`; a whole single file retains the physical 16 KiB
limit and can use up to 48 KiB of returned UTF-8 after replacement.
Unsupported shapes use their existing owner, but a failed native call
after admission is never retried in JavaScript. The helper and its host
are packaged together and matched by the manifest digest; the retired
private single-file message is not a supported external interface.
This is not full `relai_read` migration.

To build a local npm candidate from the repository root on Linux x64:

    node scripts/pack-plugin.mjs --native-read-toolchain-bin /absolute/rust-1.95/bin

Omit the flag for the existing JavaScript-only package.

The npm packer compiles the project-owned Node runtime to JavaScript in its
private staging directory. The source checkout and Electron packaging are
unchanged.
