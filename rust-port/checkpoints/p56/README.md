# P56 backend and MCP behavior

P56 adds an internal Process List projection, expands four existing
workflows, and verifies two more workflow and protocol boundaries.
No new MCP action or file grant is exposed.

| Change | Acceptance check | Scope |
| --- | --- | --- |
| TypeScript Related locates a first-line typed exported function and its named importer. | [TypeScript locations](accept-typescript-related.mjs) | Two exact already-granted sibling `.ts` files. Locations only: no source snippets, signatures, resolution, or execution. [HTTP stays unchanged](accept-typescript-related-http-boundary.mjs). |
| Rust Implementation accepts one exact `&self` requirement with its matching empty unit method. | [Receiver method](accept-trait-receiver-implementation.mjs) | One granted file. Only the explicit trait-to-implementation location is reported; no inference, execution, or LSP. |
| Fixed compact Search accepts literal horizontal tabs. | [Literal tabs](accept-literal-tab-search.mjs) | Same exact grants and result bounds. Newlines and other control bytes remain refused. The result supplies exact follow-up Read labels and lines. |
| Complete HTTP Snapshot pages order admitted labels containing interior spaces like the tag. | [Space-containing Snapshot → Search](http-space-snapshot-order.mjs) | No change to selected membership, bounded prefixes, file reads, or stdio. |
| Grouped Search → Read confirms separately selected ranges across two exact files. | [Grouped continuation](accept-grouped-search-batch-read.mjs) | Six response-derived ranges and one mixed-grant refusal. Already worked on P55; this is verification only. |
| HTTP Read → Search keeps explicit context out of that connector scope. | [HTTP context boundary](http-read-context-boundary.mjs) | Tagged HTTP returned context; Rust refuses it. Compact HTTP works, and the same exact-grant context is independently positive on stdio. Verification only. |

The [offline Process List projection](PROCESS-LIST-PROJECTION.md) can sort
and filter a supplied owner-scoped snapshot while distinguishing unavailable,
stale, and known-empty data. There is still no trusted roster producer or
callable Process List route. See the [coverage ledger](P56-COVERAGE.md)
for the distinction between the suite and the separate component tests.
