# P53 backend and MCP behavior

All six changes apply to ordinary local Linux stdio and retain the same
grants and limits. The comparisons use generated files, not live workspaces.

| Change | Regression check | Scope |
| --- | --- | --- |
| **Hover** recognizes the selected name in an exact same-file `self::name` call or function-value use. | [Self-qualified Hover](accept-self-qualified-hover.mjs) | Same-file declaration and signature only. No module resolution, language server, or source excerpt. |
| **Semantic Search** can return the declaration header of an exact function with up to four plain type parameters. | [Generic Search](accept-generic-header-search.mjs) | Same single granted Rust file. The stock parser confirms spans and tokens; this does not compare indexing or ranking. Bounds, lifetimes, const parameters, and bodies remain outside the subset. |
| **Audit** reports the name, file and test-file counts, and language totals when the observed sibling JavaScript files belong to one confirmed module. | [Audit module](accept-audit-module.mjs) | Uses only files already read for that Audit. The tagged analyzer is run on synthetic in-memory rows; there is no full stock Audit parity claim. |
| **Snapshot** orders a complete, uncapped list of supported ASCII labels to match the stock traversal. | [Snapshot to Read](accept-snapshot-display-order.mjs) | No change in what is picked for capped, incomplete, nonportable, or connector results. Verifies a range of the first displayed file by using that result as the next Read input. |
| **Directory Read** uses the stock ordering for eligible exhaustive pages containing underscores or hyphens. | [Directory order](accept-portable-directory-order.mjs) | Only already-selected label order changes; cap, response size, and membership are unchanged. This is not a directory listing or extra grant. |
| Four existing **MCP tool descriptions** include the stock client-facing progress and completion labels. | [Invocation labels](accept-catalog-labels.py) | No new capabilities, permission metadata, or tool admissions. The [retained catalog check](accept-retained-catalog.py) still compares all other fields. |

Read and Snapshot order changes cover only the tested portable ASCII
subset, not general collation. In both cases file selection precedes sorting.
See the [binding ledger](P53-COVERAGE.md) for release coverage.
