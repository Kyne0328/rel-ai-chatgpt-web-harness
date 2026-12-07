# P83 backend and MCP behavior

See the [coverage table and action ledger](P83-COVERAGE.md) for bounded
Linux evidence and which released action families remain unverified.

| Workflow | Linked acceptance check | Scope |
| --- | --- | --- |
| JavaScript Related follows a named function into a literal import alongside other named values. | [Grouped value import](accept-javascript-grouped-import-related.mjs) | Exact sibling locations only, for up to four distinct original names. No import execution, resolver or additional access. |
| Inspect Diagnostics reports granted filename language counts for a mixed-language library without an entry-point file. | [Library diagnostics](accept-inspect-diagnostics-language-count.mjs) | Filename metadata only. Architecture still requires an entry-point hint; tools and language servers are not run. |
| Snapshot refreshes root Cargo and Go manifests as files change, without promoting nested manifest names. | [Monorepo refresh](accept-snapshot-monorepo-refresh.mjs) | Verification only. One ordinary connection per implementation and unchanged exact grants. |
| Default grouped Search works on one explicitly named file from a two-file grant. | [Exact selected member](accept-default-selected-member.mjs) | Uses one snapshot and opens neither the granted sibling nor an ungranted control. No implicit pair search. |
| Template discovery returns an empty list when the client is not eligible for an artifact template. | [Empty template catalog](accept-empty-template-catalog.py) | No file access, artifact issuance, or capability is added. The eligible catalog and refusal controls are unchanged. |
| One loopback client closes and another retains its own connection and completes an exact Read. | [Peer-close continuity](http-peer-close-continuity.mjs) | Verification only. Local synthetic clients send sequential MCP calls on independent sockets. |
