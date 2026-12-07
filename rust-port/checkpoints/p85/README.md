# P85 backend and MCP behavior

See the [coverage table and action ledger](P85-COVERAGE.md) for bounded
Linux evidence and which released action families remain unverified.

| Workflow | Linked acceptance check | Scope |
| --- | --- | --- |
| Exact, case-insensitive ASCII Search works in one granted UTF-8 file with multilingual notes. | [Folded UTF-8 Search](accept-sole-folded-utf8-search.mjs) | Returns original content, matches only safe ASCII case folds, and preserves limits, broader query refusals, and grants. |
| JavaScript and TypeScript Related find a direct named import after other ordinary imports. | [Import prelude navigation](accept-related-import-preamble.mjs) | Only exact existing sibling positions in the first five lines; earlier imports are not opened or resolved. |
| An authenticated loopback client can discover and invoke exact Read without optional implementation information. | [Discover, list and call](http-discovery-catalog-minimal-client.mjs) | Verification only. Required protocol metadata, access and known cache differences stay unchanged. |
| A changed text file’s old resource link tells its owner to request a fresh link. | [Stale link recovery](accept-stale-resource-recovery.py) | No paths, data, new reads or new access; invalid, unissued and binary links retain their existing generic refusal. |
| A Rust qualified call and its declaration can be followed with Hover and References across the existing exact sibling grant. | [Qualified Rust navigation](accept-qualified-rust-hover-workflow.mjs) | Static declaration locations only. An exact read verifies the location; no inferred signature or provider. |
