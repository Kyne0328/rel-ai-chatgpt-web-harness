# P54 backend and MCP behavior

The new paths use only already-granted synthetic files in verification.
They do not change permission checks, model tool authority, budgets, or
which files a capped result can expose.

| Change | Acceptance check | Boundary |
| --- | --- | --- |
| Inspect `implementation` can report one explicit same-file marker-trait implementation for a unit struct. | [Marker implementation](accept-marker-implementation.mjs) | Compares three ordinary tagged fallback results and three tagged parser relations. Rust returns a location and the explicit trait-to-struct relation, not source, inferred implementations, or LSP results. |
| Large-file Read accepts one exact `paths` value together with one matching `ranges` entry. | [Single-path range](accept-single-path-range.mjs) | No top-level window override or additional grant. A narrow follow-up uses the broad Read's actual line metadata. |
| Semantic Search returns the header of exact Rust functions with supported generic path return types such as `Result<(), Error>` and `Vec<T>`. | [Generic return search](accept-generic-return-search.mjs) | Same file and limits, no body or type resolution. Tagged comparisons cover parser and token facts, not ranking or index parity. |
| Inspect Impact recognizes ordinary JavaScript star re-exports and namespace star re-exports. | [Star re-export](accept-star-reexport.mjs) | Same exact sibling pair. It reports a direct file edge only; does not enumerate exports, read beyond the header, resolve a package, or run code. |
| Fully returned local HTTP Snapshot pages now use the matching portable display order. | [HTTP Snapshot to Search](http-complete-snapshot-order.mjs) | Tests that Search follows the first displayed label. Capped, partially observed, nonportable and wire-truncated results retain prior selection and order. |

The updated [retained catalog gate](accept-retained-catalog.py) verifies the
two intended changes: that ordinary Inspect advertises the narrow marker
implementation and that single-file Read describes the exception. The
[retained named re-export gate](accept-retained-named-reexport.mjs) preserves
the older positives and uses genuinely still-unsupported variants as controls.

The [P53 routing audit](P53-ROUTING.md) is the before-state, not a feature count
derived from tests. See [P54 coverage](P54-COVERAGE.md) for the verified delta.

The [HTTP marker boundary](accept-marker-connector.mjs) also checks that the
new local implementation action is not exposed through the connector.
