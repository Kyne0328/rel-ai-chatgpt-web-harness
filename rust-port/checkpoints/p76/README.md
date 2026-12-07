# P76 backend and MCP behavior

See the [coverage table and action ledger](P76-COVERAGE.md) for bounded
Linux evidence and which released action families remain unverified.

| Workflow | Linked acceptance check | Scope |
| --- | --- | --- |
| Context Search accepts one to eight fixed queries and keeps the first occurrence of duplicate literals. | [Grouped query list](accept-grouped-query-list.mjs) | Same single exact file read and total response budgets; supports exact Read continuation. |
| TypeScript Related locates exported primitive type aliases and matching type-only imports. | [Primitive alias navigation](accept-typescript-primitive-alias-related.mjs) | Static file and line locations only, no type or module resolution. |
| Workspace Profile and Inspect reflect removed or restored manifests in a live session. | [Workspace navigation transitions](accept-navigation-manifest-transitions.py) | Verification only; existing grants, metadata projections, and Tree behavior. |
| Snapshot preserves tagged file display order even when a known binary is skipped from a fully observed local page. | [Binary Snapshot and follow-up Read](accept-stdio-binary-snapshot.mjs) | No binary contents, extra observations, or changes to incomplete and capped pages. |
| An editor can echo the same finite later-line Read range at top level when following a capped response. | [Later-window continuation](accept-capped-single-later-range-echo.mjs) | Same exact range and file, retaining conflicting and open-ended window refusals. |
| Rust Definition and References can locate a bare unit function passed to a bounded same-file callback receiver. | [References](accept-callback-value-references.mjs), [Definition](accept-callback-value-definition.mjs) | Exact source token only; no callback execution, inferred calls, aliases or cross-file resolution. |
