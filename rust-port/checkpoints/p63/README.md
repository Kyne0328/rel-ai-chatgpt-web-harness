# P63 backend and MCP behavior

The [coverage table and action ledger](P63-COVERAGE.md) separate
verified cases from open parity work. The actions below use the same
existing file grants; the port does not claim release parity.

| Change | Reproduction | Scope |
| --- | --- | --- |
| Partial Read survives a binary-looking granted file and recovers when the same file becomes valid UTF-8. | [Binary partial and recovery](accept-binary-partial-recovery.mjs) | Verification only. No binary bytes leave the service, and mixed granted/ungranted requests still fail. |
| TypeScript Impact recognizes two to four named imports from a granted sibling. | [Grouped named imports](accept-typescript-grouped-named-imports.mjs) | One static file edge, not multiple dependency edges. No imported binding names or source are exposed. |
| Local Snapshot follows the release order for complete results containing file or folder names with spaces. | [Space-label Snapshot and Read](accept-stdio-space-snapshot.mjs) | Existing grants only; partial and capped inventories stay unchanged. |
| Simultaneous HTTP profiles with the same workspace alias, labels, and request IDs return only their own bytes and line positions. | [Parallel profile round trip](http-parallel-profile-roundtrip.mjs) | Verification only. Each local profile uses its existing authorization and Search-to-Read chain. |
| Grouped Search can infer context from a literal folder filter that selects one of two granted labels. | [Inferred folder Search](accept-inferred-folder-pair.mjs) | Uses only the two stored labels and may not discover new files. All-member, empty and out-of-scope filters remain refused in this mode. |
| Rust Hover shows the structural signature of a selected function with one integer or boolean parameter. | [Scalar-parameter Hover](accept-scalar-parameter-hover.mjs) | Same-file positions and a normalized placeholder; no parameter name, body, language-server result, or type inference. |

Two retained navigation checks continue to refuse wrong anchors. The
Hover check separately compares the exact previously refused sources
and original valid anchors to the tagged release.
