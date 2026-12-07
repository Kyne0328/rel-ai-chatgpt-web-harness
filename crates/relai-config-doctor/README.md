# Native configuration Doctor

This crate owns the read-only configuration Doctor executable. Build it from the repository root:

    cargo build --locked --manifest-path crates/relai-config-doctor/Cargo.toml --bin relai-mcp-config-doctor

It depends on the canonical Rust library at `crates/relai-config-domain`, not the application or service crate. The installed executable and the developer configuration CLI share the same Unix-only Doctor adapter. There is no Node runtime dependency. The Unix CLI accepts only help and `doctor [workspace-path]`; the optional path is ignored by the read-only check. No settings or workspace data are changed. Exit codes are 0 for no health error, 2 for a health error, and 1 for command or configuration-read failure. The non-Unix executable reports unsupported (69); that is not a working Windows Doctor.

A Rust installer can expose the verified binary as `relai-mcp-config`. Do not substitute the separate developer configuration CLI or replace the legacy npm entry: those have a broader command contract, including mutations that this binary does not implement.

On a native Linux host, run the locked build and synthetic read-only smoke
with `python3 scripts/check-config-doctor-platform.py --expect linux`.
On native Windows, the same script with `--expect win32` checks the
unsupported response; it does not certify Windows functionality.
See the [public binding maturity ledger](../../docs/cutover/README.md)
for coverage and its evidence rules.
