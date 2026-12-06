# Which actions reach the normal Rust MCP service?

This is a **source audit of P53**, not a new set of functional test results.
The normal Linux stdio service has a scoped handler for **13 of the 101**
released bindings: Read, Snapshot, both Search actions, and nine Inspect
actions. They are the union over eligible grants, not one connection's catalog.
**88 actions do not reach a handler at that ordinary entry point.**

| Routing class | Count | What the code establishes |
| --- | ---: | --- |
| Ordinary, scoped | 13 | Read, Snapshot; Search text and semantic; Inspect symbol, definition, references, hover, related, impact, trace, architecture and audit. Each accepts only supported inputs. |
| Separate restricted path only | 11 | Seven Work actions (begin, context, plan, status, finish, complete, cancel); Edit; and Changes diff, replay and restore. These paths have independent admission. They are not extra tools available to a normal file-grant session. |
| Not routed at the ordinary entry; no additional path credited here | 77 | 8 other Work actions, 3 other Changes actions, 2 Inspect actions (implementation and diagnostics), and all 64 bindings from the nine remaining families. This is not a claim that no related code exists anywhere. |

For all **101** rows, the [routing crosswalk](p53-stdio-routing.csv) links the
released contract and relevant Rust dispatch or rejection branch. Its
verification column comes separately from the [P53 functional evidence
ledger](../p53/p53-binding-ledger.json). The counts happen to coincide:
13 ordinary bindings have current bounded positive evidence, and 11 restricted
bindings have earlier evidence. Neither a source path nor a positive fixture
proves full release parity.

## How the audit works

1. The [stock registry](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/d3fe775b8f61d858c6e205fba970bc4a21f43376/src/tools/actionRegistry.js#L121-L229) supplies the binding universe, including the Inspect field map and the distinct finish/complete aliases. This is not a count of files, functions, endpoints, or line coverage.
2. For [the published Linux feature selection](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/6eeb83723f99ecf9e0ec4016432e34f88cd23bc4/rust-port/backend/README.md), trace the [ordinary stdio branch](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/6eeb83723f99ecf9e0ec4016432e34f88cd23bc4/rust-port/backend/stage/app-service/src/release_dashboard/stdio.rs#L41-L76) through its [resource wrapper](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/6eeb83723f99ecf9e0ec4016432e34f88cd23bc4/rust-port/backend/stage/app-service/src/stdio_file_resources.rs#L394-L458). This wrapper handles two Read variants, not two more actions.
3. The [ordinary release dispatcher](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/6eeb83723f99ecf9e0ec4016432e34f88cd23bc4/rust-port/backend/stage/app-service/src/mcp.rs#L351-L435) lists based on the grant and ends in an unknown-tool rejection. Inspect routes are further restricted by the [file-grant adapters](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/6eeb83723f99ecf9e0ec4016432e34f88cd23bc4/rust-port/backend/stage/app-service/src/repo_read.rs#L469-L525), [anchored action dispatch](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/6eeb83723f99ecf9e0ec4016432e34f88cd23bc4/rust-port/backend/stage/app-service/src/repo_read.rs#L657-L703), [qualified Rust actions](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/6eeb83723f99ecf9e0ec4016432e34f88cd23bc4/rust-port/backend/stage/app-service/src/released_qualified_rust.rs#L54-L61), [JS review actions](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/6eeb83723f99ecf9e0ec4016432e34f88cd23bc4/rust-port/backend/stage/app-service/src/released_grant_review.rs#L27-L37), and [symbol/reference fallback](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/6eeb83723f99ecf9e0ec4016432e34f88cd23bc4/rust-port/backend/stage/app-service/src/released_symbol.rs#L397-L438).
4. The [separate launcher branches](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/6eeb83723f99ecf9e0ec4016432e34f88cd23bc4/rust-port/backend/stage/app-service/src/bin/relai-service.rs#L247-L305) and [Work-only action filter](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/6eeb83723f99ecf9e0ec4016432e34f88cd23bc4/rust-port/backend/stage/app-service/src/released_work_session.rs#L452-L531) are disjoint from that ordinary dispatcher. String mentions, preview-only names, dashboard routes and resources are not callable release actions.

To reproduce from a checked-out copy of P53, run
`python3 map-p53-routing.py /path/to/p53 > reproduced.csv` and compare
with the checked-in CSV. The generator pins the audited inputs, classifies the
bindings from the reviewed branches, then joins the separately published test
status. No service, repository provider or user profile is run or opened.
