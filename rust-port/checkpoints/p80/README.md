# P80 backend and MCP behavior

See the [coverage table and action ledger](P80-COVERAGE.md) for bounded
Linux evidence and which released action families remain unverified.

| Workflow | Linked acceptance check | Scope |
| --- | --- | --- |
| Snapshot identifies a 256 KiB file with spaces in its name; Read previews it and uses that receipt to request precise lines. | [Snapshot to capped Read](accept-snapshot-to-capped-exact-read.mjs) | Verification only. Snapshot discloses no content; the Read uses the existing exact grant and preserves CRLF and Unicode. |
| A fresh client can reuse the catalog Tree URI before relisting and see an already-granted file added while offline. | [Cached URI reconnect](accept-catalog-cached-uri-reconnect.py) | Verification only. The catalog URI and grant stay unchanged; each read recomputes the private result. |
| Rust Definition and References recognize direct uses of a function in a typed local initializer. | [Definition](accept-typed-local-definition.mjs), [References](accept-typed-local-references.mjs) | Same-file scalar values and bare `fn()` bindings. It reports the written reference, not later calls through a local alias. |
| Grouped Search in explicit auto mode can return focused or moderate context and compact empty results in one response. | [Grouped automatic Search](accept-grouped-auto.mjs) | Up to eight case-sensitive printable ASCII queries on one already-granted file; existing aggregate limits are unchanged. |
| Startup advertises Snapshot only when the client has a file grant and lists a manifest only when that manifest is granted. | [Startup catalog](accept-snapshot-startup-catalog.mjs) | Verification only across fresh starts. Rust keeps stricter published input requirements than the tag. |
| TypeScript Related links a named export to its direct use through a namespace import. | [Namespace member navigation](accept-typescript-namespace-reference-related.mjs) | Only the exact sibling and written member location. No module resolution, runtime behavior, or source excerpts. |
