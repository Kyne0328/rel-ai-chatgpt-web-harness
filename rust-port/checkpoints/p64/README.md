# P64 backend and MCP behavior

The [coverage table and action ledger](P64-COVERAGE.md) distinguish
verified Linux cases from unresolved release parity. File grants do not change.

| Change | Acceptance check | Scope |
| --- | --- | --- |
| Read returns the granted working-tree bytes, not the staged Git version. | [Working-tree Read](accept-working-tree-read.mjs) | Verification only. Current CRLF bytes and a separately granted ignored file match the tagged release, and Git's index is unchanged. |
| Compact multi-query Search accepts a literal folder filter selecting one of two granted labels. | [Compact folder batch](accept-compact-folder-batch.mjs) | Searches only the selected stored label, without discovery or higher limits. |
| Rust Definition follows an exact `self::name` call or function-value use to a zero-parameter function. | [Self-qualified Definition](accept-self-qualified-definition.mjs) | Same granted file, exact anchor, structural locations only. No other qualifier, source excerpt, or language provider. |
| Workspace Tree and Inspect show the release's order for eligible granted labels with spaces. | [Navigation space order](accept-navigation-space-order.py) | Metadata display only. The same labels are selected; neither file bytes nor protected names are returned. |
| Stdio and HTTP preserve their distinct manifest preview budgets. | [Manifest byte boundary](http-stdio-manifest-byte-boundary.mjs) | Verification only. Stdio includes the 8,000-byte manifest but not the 8,001-byte one; HTTP lists both without bodies and returns bytes only through the subsequent exact Reads. |
| TypeScript Impact recognizes a grouped named re-export from a granted sibling. | [Grouped named re-exports](accept-typescript-grouped-named-reexports.mjs) | One static file edge for two to four distinct value bindings. No alias or source body returned. |

Retained fixture updates check the newly supported exact Rust and
TypeScript cases against v1.3.0, while preserving adjacent refusals.
The [older navigation fixture](accept-retained-navigation-order.py)
now compares its interior-space example to the tagged order rather than
the obsolete byte order, with membership and non-order fields unchanged.
