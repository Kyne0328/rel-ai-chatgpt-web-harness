# P71 backend and MCP behavior

The [coverage table and action ledger](P71-COVERAGE.md) distinguish
verified Linux cases from unresolved release parity. File grants do not change.

| Change | Acceptance check | Scope |
| --- | --- | --- |
| A capped two-window Read accepts a matching default start at line one. | [Capped two-window echo](accept-capped-two-prefix-default-echo.mjs) | Same exact granted file, same two effective windows and limits. |
| Grouped case-insensitive Search can infer context for an existing exact pair or a folder selecting one file. | [Inferred folded scope](accept-inferred-folded-scope.mjs) | Same two grants, explicit context option, bounded ASCII snapshots. Inferred tab patterns stay refused. |
| Rust Trace follows an exact same-file function call beside one literal constant. | [Const companion Trace](accept-const-companion-trace.mjs) | Same-file structural positions and read order only, not the tagged repository graph. Constant names, values and bodies stay omitted. |
| TypeScript Related locates bounded multiline typed exports and an exact named sibling import. | [Multiline TypeScript export](accept-typescript-multiline-export-related.mjs) | Existing grants and prefix bounds, locations only, no signature, source, or runtime. |
| HTTP Snapshot counts JSON escaping in its filename-list limit. | [Escaped Snapshot wire limit](http-escaped-snapshot-wire-limit.mjs) | Verification only. An omitted granted label can still be found through scoped Search and used in an exact Read. |
| Workspace Tree and Inspect preserve release order for eligible labels with apostrophes or parentheses. | [Navigation punctuation](accept-navigation-punctuation.py) | Only presentation order changes; no new labels, bytes or permissions. |

The retained [folded pair](accept-explicit-folded-pair.mjs) and
[inferred folder](accept-inferred-folder-pair.mjs) checks replay their
exact old requests against tagged stock on the same linked binary.
Only the newly supported folded requests become positives.
