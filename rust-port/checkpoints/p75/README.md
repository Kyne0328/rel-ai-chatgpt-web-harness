# P75 backend and MCP behavior

See the [coverage table and action ledger](P75-COVERAGE.md) for bounded
Linux evidence and which released action families remain unverified.

| Workflow | Linked acceptance check | Scope |
| --- | --- | --- |
| Workspace Profile recognizes ordinary Cargo and Python manifests, including both in one workspace. | [Rust and Python profile](accept-rust-python-profile.py) | Existing behavior verified; no commands or manifest contents. |
| TypeScript Related locates explicitly typed exported const arrow functions and their named sibling imports. | [TypeScript arrow navigation](accept-typescript-arrow-related.mjs) | Static file and line locations only, on the existing exact file grant. |
| Read accepts an equal capped line-one prefix echoed in a single explicit range and at the top level. | [Prefix range compatibility](accept-capped-single-prefix-range-echo.mjs) | Same single scan window, output caps, and exact file grant. |
| Rust References and Definition can locate identifiers in the written arms of a bounded conditional. | [References](accept-conditional-references.mjs), [Definition](accept-conditional-definition.mjs) | One supported expression per arm; no condition evaluation or project-wide resolution. |
| Grouped Search can match two fixed printable ASCII queries case-insensitively. | [Case-insensitive Search and Read](accept-grouped-query-folded.mjs) | One exact ASCII file; shared budgets and returned source casing remain intact. |
| Workspace Tree and Inspect order existing names containing commas, ampersands, and plus signs consistently with the release. | [Navigation ordering](accept-navigation-common-punctuation.py) | Display only; same observed names and permissions. |
