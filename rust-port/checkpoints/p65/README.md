# P65 backend and MCP behavior

The [coverage table and action ledger](P65-COVERAGE.md) distinguish
verified Linux cases from unresolved release parity. File grants do not change.

| Change | Acceptance check | Scope |
| --- | --- | --- |
| TypeScript Impact recognizes an exact sibling import containing a default and named value bindings. | [Default and named TypeScript imports](accept-typescript-default-and-named-imports.mjs) | One static edge between the same two granted files. No binding names or source are returned. |
| A large Read returns eight real windows, then accepts smaller follow-up ranges derived from those receipts. | [Eight-window continuation](accept-eight-window-continuation.mjs) | Verification only. Exact 256 KiB granted file, 16 KiB of selected lines, unchanged budgets and UTF-8 handling. |
| Explicit case-insensitive grouped Search can use a literal folder selecting exactly one granted label. | [Folded folder context](accept-folded-folder-context.mjs) | Same two grants; selects one fully ASCII file and preserves the original source case. Other selectors and access rules remain unchanged. |
| A truncated HTTP Search can be narrowed to each granted label, then followed by one exact Read batch. | [Capped Search and exact Read](http-capped-search-exact-range-followup.mjs) | Verification only. Three exact windows, including two in the same file, preserve order and byte digests. |
| Workspace Profile and Inspect list six additional root project manifest names. | [Profile manifests](accept-profile-manifests.py) | Files must already be granted. Only existence and the fixed names are observed; no contents or commands are read or run. |
| Rust References reports exact `self::name` calls and uses of a selected zero-parameter function. | [Self-qualified References](accept-self-qualified-references.mjs) | Same granted file, structural locations and counts only. Other qualifiers and unsupported signatures remain refused. |

Retained negatives still cover unsupported arguments and import forms.
The new checks compare the exact previously declined valid cases to the
tagged release.
