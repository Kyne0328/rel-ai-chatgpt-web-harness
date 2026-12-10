# Native configuration Doctor

This crate owns the read-only configuration Doctor executable. Build it from the repository root:

    cargo build --locked --manifest-path crates/relai-config-doctor/Cargo.toml --bin relai-mcp-config-doctor

It depends on the canonical Rust library at `crates/relai-config-domain`, not the application or service crate. The installed executable and the developer configuration CLI share the same read-only Doctor adapter on supported platforms. There is no Node runtime dependency. The Unix and Windows CLIs accept only help and `doctor [workspace-path]`; the optional path is ignored by the read-only check. No settings or workspace data are changed. Exit codes are 0 for no health error, 2 for a health error, and 1 for command or configuration-read failure. Windows reads local NTFS only and refuses redirected paths or configuration that is not user-controlled. Other unsupported platforms report exit 69.

The native release-identity Debian package installs the verified binary at `/usr/bin/relai-mcp-config`. Run `/usr/bin/relai-mcp-config doctor` for its redacted, read-only report. It does not replace the separate developer or npm configuration CLI, which has a broader command and output contract. The development-candidate Debian package keeps its separate layout.

On a native Linux host, run the locked build and synthetic read-only smoke
with `python3 scripts/check-config-doctor-platform.py --expect linux`.
On native Windows, use the isolated owner fixture runner:
```powershell
$env:RUSTUP_TOOLCHAIN = "1.95.0"
pwsh -NoProfile -File scripts/with-windows-fixture-owner.ps1 python scripts/check-config-doctor-platform.py --expect win32
```
This is a read-only synthetic smoke on local NTFS, not complete Windows parity.
See the [public binding maturity ledger](../../docs/cutover/README.md)
for coverage and its evidence rules.
