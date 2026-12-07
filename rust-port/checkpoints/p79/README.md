# P79 backend and MCP behavior

See the [coverage table and action ledger](P79-COVERAGE.md) for bounded
Linux evidence and which released action families remain unverified.

| Workflow | Linked acceptance check | Scope |
| --- | --- | --- |
| Read refreshes byte content, layout, and the digest after an in-place editor change during the same session. | [In-place read refresh](accept-inplace-editor-read-refresh.mjs) | Verification only; even with unchanged file identity, length, and mtime; access unchanged. |
| TypeScript Related can locate a named default function and its same-name default import. | [Default function navigation](accept-typescript-default-function-related.mjs) | Existing exact siblings, explicit primitive signatures, no renamed binding inference. |
| Rust Definition and References find calls in the written arms of a simple exhaustive enum dispatch. | [Definition](accept-enum-dispatch-definition.mjs), [References](accept-enum-dispatch-references.mjs) | Same-file direct tokens; no match evaluation, resolver, or external bindings. |
| A workspace roster entry leads to its own Tree and Inspect results when two configured workspaces share a relative basename. | [Workspace roster navigation](accept-workspace-roster-navigation.py) | Verification only; the scoped Rust client shows only the already-granted workspace. |
| Grouped context Search can use up to eight fixed queries on one explicitly named member of an existing two-file grant. | [Exact-member grouped Search](accept-grouped-query-exact-member.mjs) | Reads one existing snapshot; no default pair search or change to aggregate limits. |
