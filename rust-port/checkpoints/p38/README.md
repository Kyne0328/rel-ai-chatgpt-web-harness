# P38 backend/MCP verification

- Ordinary Inspect can locate one requested plain constant or immutable
  static in a granted Rust file containing up to eight distinct plain scalar
  declarations. It returns the same declaration metadata, not values or
  sibling content. Unsupported siblings, duplicates, hidden labels, and
  repository-wide sources are excluded.
- Ordinary stdio lists the same available read-only tools in tagged order.
  No tool becomes available because of its position.
- The visible file-read summary matches the tagged UTF-8 truncation suffix.
  Structured read results and granted-byte limits do not change.
- The [read-only workflow smoke](WORKFLOW-NOTES.md) exercises Snapshot,
  Search, Read, and Inspect in one actual stdio session. The profile restart
  smoke confirms that two clean ordinary starts return identical scoped
  metadata without changing the disposable config or workspace.

These are scoped ordinary Linux checks. They do not establish full binding,
connector, desktop, or cross-platform parity.

The read-only configuration Doctor puts errors before warnings and keeps its
existing redacted findings. Its smoke takes `--prior`, `--prior-sha256`,
`--service` and `--sha256` (pass the Doctor executable, not the MCP
service). Build this separate binary with `--features installed-config-doctor
--bin relai-mcp-config-doctor`. It uses temporary fixtures only.

For tagged symbol and read replay, run the `accept-*.mjs` scripts with
pinned Node 26.8.2 and these positional inputs: exact 1.3.0 checkout, prepared
stock checkout, linked candidate binary, candidate SHA-256, `candidate`.
`accept-tool-order.py --help` gives the explicit prior and stock inputs.
