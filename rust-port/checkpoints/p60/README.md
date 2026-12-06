# P60 backend and MCP behavior

P60 adds a private Tidy Plan candidate projection, improves four
existing exact-grant workflows, and verifies a separate HTTP refresh
workflow. It does not expose a new MCP action.

| Change | Acceptance check | Scope |
| --- | --- | --- |
| Explicit grouped context Search accepts ASCII case-folding across two exact grants. | [Folded context pair](accept-explicit-folded-pair.mjs) | Ordinary stdio, fixed printable ASCII pattern and fully ASCII selected file contents. Returns original case; no inferred, automatic, larger grant, or connector expansion. |
| Definition finds a selected crate-visible Rust function through a bare call or function-value use. | [Crate-visible Definition](accept-crate-visible-definition.mjs) | Single exact granted file and verified anchor. No provider, source excerpt, or broadened qualified syntax. |
| TypeScript Impact recognizes a complete static named re-export, including an alias. | [Named TypeScript re-export](accept-typescript-named-reexports.mjs) | Same granted sibling pair; direct edge only, no enumerating exports, resolver, execution, or connector changes. |
| A large exact-file Read accepts matching top-level line endpoints on a `paths` plus one matching range request. | [Explicit-window echo](accept-explicit-path-default-echo.mjs) | No additional effective window. Conflicting or open-ended defaults still refuse; existing byte and line limits stay in effect. |
| HTTP Snapshot, Read and Search refresh after a granted file disappears and is recreated. | [Refresh workflow](http-snapshot-refresh-workflow.mjs) | Same service and grants, local generated fixture. The stale label is reported unavailable; new bytes, digest, and Search line match the current file. No product change for this check. |

The [Tidy projection](P60-TIDY-PROJECTION.md) validates already-admitted
owner/task evidence, selects bounded candidates and caps plan lifetimes
without storing a plan. It still needs a real owner and private custodian.
