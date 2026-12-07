# Rel.AI local MCP service

`relai-mcp` is the canonical local MCP stdio service. The embedded Rust
application imports the same startup grant selector, request admission,
connection dispatcher, and checked framing. Its remaining MCP families use
their existing application implementations.

Build and run on Linux with the repository Rust toolchain:

```sh
cargo build --locked --release --manifest-path crates/relai-mcp/Cargo.toml
crates/relai-mcp/target/release/relai-mcp --stdio --config <absolute-config-path>
```

Without grants this process offers workspace metadata only. An owner can
select one configured workspace with `REL_AI_MCP_READ_WORKSPACE` and supply
an exact JSON list of permitted paths with `REL_AI_MCP_READ_PATHS`, a separate
exact directory list with `REL_AI_MCP_READ_DIRECTORIES`, or both. Neither
configuration membership nor an MCP request grants access. There is no SQL
task attachment, network listener, connector, write, shell, or fallback.
The process owns bounded ordinary file reads and directory listings, named
granted project skills, and per-connection exact resources through the
canonical `relai-read-action` crate.

This executable isn't the installed Node launcher yet. It doesn't claim
whole-action parity with the installed product, Windows support, or the
other MCP families. Matching Linux smoke entry points are
`rust-port/backend/tests/backend-smoke.py` and
`rust-port/backend/tests/backend-granted-read-smoke.py` (give either the
path to the built service).
