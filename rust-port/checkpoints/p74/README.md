# P74 backend and MCP behavior

See the [coverage table and action ledger](P74-COVERAGE.md) for the difference
between scoped current Linux evidence and full release parity.

| Change | Linked acceptance check | Scope |
| --- | --- | --- |
| Two-query grouped Search respects smaller shared byte and result budgets. | [Grouped Search budgets](accept-grouped-query-budgets.mjs) | Existing file grant, reusable snapshot, and maximum limits. |
| Rust Definition handles a supported `self::name` terminal with a scalar parameter. | [Self-qualified Definition](accept-self-qualified-parameter-definition.mjs) | Same-file static location only; no new qualifier forms or provider. |
| TypeScript Related locates a bounded ordinary exported enum and exact sibling import. | [Enum Related](accept-typescript-enum-related.mjs) | Positions only; no member text, values, or runtime resolution. |
| Aggregate Read can recover precise Unicode windows after clipping a large exact batch. | [Read receipt recovery](accept-escaped-aggregate-read-recovery.mjs) | Verification only; unchanged content and grant limits. |
| Managed HTTP uses the current exact-granted file bytes after a clean restart. | [Restart source refresh](http-managed-restart-source-refresh.mjs) | Verification only; same synthetic configuration and exact file grants. |
| Workspace Profile honors package-manager precedence without considering ungranted lockfiles. | [Package-manager precedence](accept-package-manager-precedence.py) | Verification only; npm, Yarn and pnpm metadata, no file-content access. |
