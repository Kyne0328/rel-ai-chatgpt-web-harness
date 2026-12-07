# P78 backend and MCP behavior

See the [coverage table and action ledger](P78-COVERAGE.md) for bounded
Linux evidence and which released action families remain unverified.

| Workflow | Linked acceptance check | Scope |
| --- | --- | --- |
| Rust Definition and References find identifiers in explicit terminal returns and a bounded early return with a final fallback. | [References](accept-explicit-return-references.mjs), [Definition](accept-explicit-return-definition.mjs) | Static same-file tokens only; both written expressions, no evaluation. |
| Capped Read preserves CR and Unicode line separator bytes without shifting LF-based line numbers. | [Read editor line separator continuation](accept-capped-editor-line-separators.mjs) | Verification only; numbered ranges, digest, and empty past-EOF receipt. |
| TypeScript Related follows an explicitly type-only named member of a mixed import list. | [Inline type-only import navigation](accept-typescript-inline-type-import-related.mjs) | Bounded exact sibling declarations; positions only, no resolver or runtime. |
| Explicit fixed case-insensitive Search can find ASCII text in a granted UTF-8 file containing unrelated Unicode text. | [Folded Search and exact Read](accept-folded-unicode-source.mjs) | Exact member of a pair only, unchanged caps, no ambiguous cross-ASCII folding. |
| An exactly-at-limit file from Tree still feeds an exact Read; the larger granted peer remains outside the narrower Tree projection. | [Navigation boundary](accept-navigation-exact-size-boundary.py) | Verification only; Rust's existing 96 KiB resource observation limit is deliberately retained. |
| Local Snapshot shows the read-only portion of the released Search and Read guidance. | [Snapshot and follow-up Read](accept-snapshot-readonly-flow.mjs) | Literal release prefixes only; excludes unsupported claims about adaptive defaults or editing, and drops advice before crowding an existing receipt. |
