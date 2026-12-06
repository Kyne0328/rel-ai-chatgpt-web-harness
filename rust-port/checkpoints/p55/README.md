# P55 backend and MCP behavior

Five ordinary or localhost workflows accept more of the same exact-grant
inputs. They do not add file authority, change budget limits, or invoke
a provider or workspace index.

| Change | Acceptance check | Boundary |
| --- | --- | --- |
| Rust marker-implementation lookup accepts exact `pub(crate)` declarations and empty multiline blocks. | [Marker layout](accept-marker-layout.mjs) | Same granted file, one explicit trait-to-unit-struct relation; no resolution, source excerpts, nonempty bodies, or LSP. |
| Large-file Read accepts an echoed default window when it exactly repeats the first of two explicit ranges. | [Two-window Read](accept-two-window-default-echo.mjs) | One granted file, no separate paths list, no ambiguous or additional window, existing aggregate line and byte caps. |
| Semantic Search can return an exact one-line Rust `async fn` header for a granted file. | [Async Search → Read](accept-async-header-search.mjs) | No function body, index, or ranking claim. The follow-up reads the exact returned location and checks the original bytes. |
| Impact recognizes a first-line named TypeScript import between two exact granted sibling `.ts` files. | [TypeScript Impact](accept-typescript-impact.mjs) | Direct file edge only. No type-only or inferred path, package resolution, declaration file, JS/TS mixing, execution, Related, or connector scope. |
| HTTP Snapshot applies portable display ordering after a known binary skip when all grants were examined. | [Binary skip → Snapshot → Search](http-binary-snapshot-order.mjs) | Only already-returned text labels are sorted. The binary label remains hidden and capped, protected or unavailable cases keep their previous behavior. |

The [retained catalog check](accept-retained-catalog.py) verifies the
async Search description change and leaves the earlier schema comparisons
in place. The [coverage ledger](P55-COVERAGE.md) lists the verification
boundaries. This checkpoint adds no action binding.

A separate [HTTP boundary test](accept-typescript-impact-http-boundary.mjs)
confirms the TypeScript Impact route remains local stdio-only.
