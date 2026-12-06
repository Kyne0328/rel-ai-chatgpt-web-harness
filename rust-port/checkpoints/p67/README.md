# P67 backend and MCP behavior

The [coverage table and action ledger](P67-COVERAGE.md) distinguish
verified Linux cases from unresolved release parity. File grants do not change.

| Change | Acceptance check | Scope |
| --- | --- | --- |
| Exact Read keeps two visually alike Unicode paths distinct through a ranged continuation. | [Unicode Read continuation](accept-distinct-unicode-read-continuation.mjs) | Verification only. Each path was already granted separately; a related ungranted path is refused. |
| Rust Implementation locates a matching trait method with a simple scalar result. | [Scalar method implementation](accept-scalar-method-implementation.mjs) | Same granted file, matching boolean or `u8` spelling and a single plain literal. No method body, value, or provider output. |
| JavaScript Related locates a bounded scalar constant and its matching named sibling import. | [JavaScript scalar Related](probe-related-const.mjs) | Exact existing file grants and location metadata only. The initializer is not returned. |
| Local case-sensitive compact Search accepts a literal tab in a single pattern. | [Compact single tab](accept-compact-single-tab.mjs) | Exactly two already-granted portable file labels; existing selectors, limits and folded/HTTP behavior are unchanged. |
| A local artifact Read tolerates explicitly disabled guidance. | [Artifact without guidance](accept-artifact-no-guidance.py) | Only the literal `guidanceMode: "none"` is inert. File eligibility, bytes, linked session and expiry are unchanged. |
| A same-size file update invalidates the old local artifact receipt. | [HTTP and stdio artifact revision](http-stdio-artifact-revision.mjs) | Verification only. Fresh local artifacts and explicitly scoped HTTP Reads agree with the tagged HTTP bytes before and after the update. |

The retained catalog comparison was rerun on the same linked binary.
It checks that the artifact branch exposes only the literal disabled-guidance
option, while all other fields and non-catalog replies remain unchanged.
