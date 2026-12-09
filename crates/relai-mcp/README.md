# Rel.AI local MCP service

`relai-mcp` is the canonical local MCP stdio service. The embedded Rust
application imports the same startup grant selector, request admission,
connection dispatcher, and checked framing. Read and bounded Snapshot are
ownership slices of this standalone service. Its remaining MCP families use
their existing application implementations.

Build with the repository Rust toolchain. Run the executable as shown (use the
`relai-mcp.exe` suffix on Windows):

```sh
cargo build --locked --release --manifest-path crates/relai-mcp/Cargo.toml
crates/relai-mcp/target/release/relai-mcp --stdio --config <absolute-config-path>
```

Without grants this process offers no file access (Linux can still show workspace metadata). An owner can
select one configured workspace with `REL_AI_MCP_READ_WORKSPACE` and supply
an exact JSON list of permitted paths with `REL_AI_MCP_READ_PATHS`, a separate
exact directory list with `REL_AI_MCP_READ_DIRECTORIES`, or both. Neither
configuration membership nor an MCP request grants access. There is no SQL
task attachment, network listener, connector, write, shell, or fallback.
The process owns bounded ordinary file reads and directory listings, named
granted project skills, and per-connection exact resources through the
canonical `relai-read-action` crate. On Linux, Windows and macOS, the native
Snapshot dispatcher calls `relai-snapshot::action` in-process. It inventories
only the same explicit primary file grants. It does not scan paths, resolve skills,
use secondary/directory grants, or inspect Git. A local call can include
only the previously supported exact granted top-level Cargo.toml/go.mod
contents. Snapshot does not create any grant.

On Windows, this route uses only owner-controlled local NTFS setup with an
exact configured alias and explicit ordinary files. It rejects reparse
points, directory grants, path-style workspace selectors and resource
requests, and reads at most 96 KiB per file before rendering text.

On macOS, only exact ordinary files under one owner-controlled local APFS root
are available. The gate requires at least macOS 15.4 (Darwin 24.4), refuses
symlinks, nonlocal/cross-volume targets, and a replaced root, and reads no
more than 96 KiB per file. Snapshot uses that same grant and file-size ceiling,
probing at most the first 8,000 bytes for each eligible primary file.
It reports grant coverage, not a scan of the workspace; only a fully observed,
explicitly granted top-level Cargo.toml or go.mod can supply manifest content.
Directory, resource, Search and Work routes are not available on macOS.
Run `cargo test --locked --manifest-path
crates/relai-mcp/Cargo.toml --test macos_stdio_read` on that platform.

This executable isn't the installed Node launcher yet. It doesn't claim
whole-action parity with the installed product or the
other MCP families. Matching Linux smoke entry points are
`rust-port/backend/tests/backend-smoke.py` and
`rust-port/backend/tests/backend-granted-read-smoke.py` (give either the
path to the built service). The Linux Snapshot gate is
`rust-port/backend/tests/backend-snapshot-smoke.py --canonical-boundary`.


On Linux the same exact primary file grant also supplies Snapshot and
bounded text Search (compact, ASCII case-fold, local batch/context/auto).
Search shares the pinned Read I/O and never scans directories, hidden
neighbors, secondary roots, or an index. The embedded host retains its
separately implemented, explicit semantic/Inspect extension; this standalone
binary does not advertise it. The Windows catalog is unchanged and remains
limited to already-granted exact ordinary file Read.
