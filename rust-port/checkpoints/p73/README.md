# P73 backend and MCP behavior

See the [coverage table and action ledger](P73-COVERAGE.md) for the difference
between bounded current Linux evidence and full release parity.

| Change | Linked acceptance check | Scope |
| --- | --- | --- |
| Inspect Diagnostics reports verified filename language counts. | [No-target Diagnostics](accept-inspect-diagnostics-language-count.mjs) | Exact mixed-language source-file grants; no source reads, manifest inspection or language-server/command execution. |
| A complete exact-grant file Read batch safely ignores a carried-over directory entry limit. | [Inert exact-batch limit](accept-inert-limit-on-exact-batch.mjs) | Same request and content budgets. Subsets, duplicates, range-only and mixed forms stay refused. |
| Workspace Inspect keeps verified Tree metadata when granted Profile metadata becomes temporarily unavailable. | [Partial Inspect metadata](accept-inspect-partial-metadata.py) | No new access. Standalone Profile does not pretend unavailable metadata is present. |
| Rust Implementation recognizes an exact same-file accessor backed by one typed field. | [Field-backed Implementation](accept-field-backed-implementation.mjs) | Structural positions only; no field names, bodies or type resolution. |
| TypeScript Related finds an original named binding inside a grouped import. | [Grouped TypeScript Related](accept-typescript-grouped-import-related.mjs) | Same granted files and prefix limits; no source or other binding names. |
| HTTP Search distinguishes a literal replacement glyph from damaged UTF-8. | [Literal glyph vs. malformed text](http-malformed-vs-literal-utf8.mjs) | Verification only: Rust deliberately refuses the malformed sibling rather than reporting a false hit. |
| One fixed grouped Search can return context for two distinct queries in the same grant. | [Grouped two-query Search](accept-grouped-query-batch.mjs) | One held snapshot, exact sole file label, same read and final response caps. |
