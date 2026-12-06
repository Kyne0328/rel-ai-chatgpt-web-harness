# Backend/MCP evidence at P42

**The port is not complete.** The tagged 1.3.0 action registry defines
**101 public tool/action bindings across 16 families**. The
[P42 ledger](p42-binding-ledger.json) assigns each binding one status:

| Evidence class | Bindings | What qualifies |
| --- | ---: | --- |
| Current, restricted positive | 10 | An affirmative ordinary public tool response was verified on the pinned P42 Linux executable. Scope and transport are recorded for each witness. |
| Earlier, restricted positive | 12 | Recorded in the [P35 ledger](../p36/P35-COVERAGE.md) but not reverified on this executable in the reviewed evidence. |
| Not established by these checks | 79 | No qualifying positive witness in either reviewed set. This does not prove the implementation is absent. |

The P35 ledger had two current positives and 16 earlier positives. Six of
those 18 actions are verified again on P42. Four more are newly represented
in the ledger: Search `semantic` and Inspect `related`, `impact` and
`audit`. That makes **22 distinct bindings with some positive evidence
across the two ledgers**, but **none is signed off for full parity by
this review**.

## Current positive coverage

| Tool family | Verified bounded actions | Transport and scope |
| --- | --- | --- |
| Read | default | Ordinary Linux stdio and authorized localhost JSON HTTP. Exact singly or doubly granted synthetic files and targeted ranges; two complete compact HTTP read replies were compared directly to stock. |
| Snapshot | default | Ordinary Linux stdio and authorized localhost JSON HTTP. Positive candidate fixture checks of exact grants and bounded manifest/file metadata; HTTP Snapshot→Read was exercised. This is not an exact full stock Snapshot DTO comparison. |
| Search | text, semantic | Ordinary Linux stdio. Scoped fixed-literal batch/context results, and an exact Rust declaration-header projection over a single file. No full index, ranking or semantic equivalence claim. |
| Inspect | symbol, definition, references, related, impact, audit | Ordinary Linux stdio. Exact Rust declaration and occurrence metadata, bounded JavaScript header/import locations, distinct direct impact edges, and Audit hotspot ordering. Stock may include additional snippets, provider fields or duplicate indexed edges that are not compared. |

The [machine-readable ledger](p42-binding-ledger.json) includes **16
qualifying witness receipts**, their SHA-256 digests, exact commands,
transport, measured fields and comparison boundaries. It uses the same
Linux executable as the 49-gate P42 grouped run. Repeated tests, request
variants, and workflow hops strengthen an existing row; they do not
increase the binding count. Listings, negative results, health, lifecycle,
resource methods and Dashboard checks stay outside this denominator.

For the Impact replay, [the retained test](accept-p42-retained-impact.mjs)
is the exact script used in the P42 group. It keeps the original Impact
projection checks; the P40 script also expected Related to reject a form
that became a tested positive in P41. Using the old refusal with the new
service would no longer be a valid retained control.

## Pinned revisions and completion criterion

- Stock [Rel.AI 1.3.0](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/commit/d3fe775b8f61d858c6e205fba970bc4a21f43376).
- [P42 source](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/commit/8cc9c8aa05d76b5e915f791e179e07103b063e52);
  linked Linux service SHA-256
  `0e237cc61ab3af2af0fc1e0876b9069590fb678de4d3f89b954acccc96290f33`.

Completion requires explicit contracts and end-to-end acceptance for
all in-scope bindings and transports, including authorization and
negative behavior. Backend state/restart support and applicable
platforms need their own evidence. These counts are not an implementation
percentage, a Windows/macOS claim, or a desktop/frontend assessment.
