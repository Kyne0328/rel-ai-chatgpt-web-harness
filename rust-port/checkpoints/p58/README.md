# P58 backend and MCP behavior

P58 makes three existing exact-grant workflows more usable and adds
three live regression checks. It does not add an MCP binding or broaden
file authority.

| Change | Acceptance check | Boundary |
| --- | --- | --- |
| TypeScript Impact recognizes complete static side-effect imports. | [Side-effect import](accept-typescript-side-effect.mjs) | Exact already-granted sibling `.ts` pair. One file-edge receipt only; no code runs, and no imports, modules, or members are resolved. |
| Rust marker Implementation recognizes a declared struct with one private primitive field. | [Scalar-field marker impl](accept-scalar-marker.mjs) | Same exact granted file and anchor. The response contains locations, not the field name, type, or body. Tuple structs and broader shapes remain unsupported. |
| Explicit normal stdio grouped context Search accepts literal horizontal tabs. | [Literal-tab context](accept-literal-tab-context.mjs) | Same case-sensitive fixed pattern, grants, and budgets. Implicit, automatic, folded and connector cases do not gain this form. The returned ranges feed into exact Read receipts. |
| Ordered two-file Read preserves BOM and CRLF across bounded continuations. | [BOM dual Read](accept-bom-dual-read-continuation.mjs) | Real existing workflow across two exact files. A mixed-grant request remains refused. No source change for this check. |
| Ordinary HTTP Read → Snapshot → Search distinguishes an empty file from one unavailable grant. | [Empty versus unavailable](http-empty-versus-unavailable-workflow.mjs) | Actual returned labels and literal drive follow-up Search; unavailable grants are not reported as complete empty results. No source change. |
| Process List stays unavailable without a trusted roster producer. | [Process List boundary](process-list-boundary.py) | Actual ordinary stdio and authorized localhost connector both refuse List and continue serving a valid granted Read. No dummy roster or new registration. |

The [owner audit and integration plan](PROCESS-LIST-OWNER.md) describes the
minimum real publisher, independent scope checks, and tests needed before
advertising Process List. See [P58 coverage](P58-COVERAGE.md) for what the
linked service suite verified.
