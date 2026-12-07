# P81 backend and MCP behavior

See the [coverage table and action ledger](P81-COVERAGE.md) for bounded
Linux evidence and which released action families remain unverified.

| Workflow | Linked acceptance check | Scope |
| --- | --- | --- |
| Rust Go to Implementation can start at a trait declaration when exactly one supported same-file implementation exists. | [Trait declaration navigation](accept-trait-declaration-implementation.mjs) | Static fallback using the tagged Rust parser relation; not language-server parity. Ambiguous declarations still refuse. |
| TypeScript Related connects a plain named class and its named value import, including local aliases. | [Class and importer navigation](accept-typescript-class-related.mjs) | Metadata only in the existing exact sibling pair; no evaluation, inherited members or namespace composition. |
| Discovery identifies the metadata-only local catalog as stateless. | [Stateless catalog](accept-no-grant-stateless-catalog.py) | No-grant stdio only. Each resource request still carries its own client identity; no new tools or access. |
| Grouped text Search can infer the only granted file and use default context; two query locations lead to an exact Read. | [Default grouped Search and Read](accept-default-grouped.mjs) | Still requires action:text and a single exact grant. No broadened query or Read budget. |
| Snapshot reports whether its entry budget was multiplied. | [Snapshot fixed budget](accept-snapshot-fixed-budget.mjs) | Local stdio reports false without changing caps, already-selected output, or HTTP behavior. |
