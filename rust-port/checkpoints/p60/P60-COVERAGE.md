# Backend and MCP evidence at P60

| Verification status | Released public action bindings |
| --- | ---: |
| Current bounded positive evidence | 14 |
| Earlier bounded evidence only | 11 |
| Not established in this ledger | 76 |
| Full release parity certified | 0 |

The rebuilt Linux service passed **163 required linked checks**. The
[machine-readable ledger](p60-binding-ledger.json) pins the binary.
The [Tidy candidate component](P60-TIDY-PROJECTION.md) passed six
standalone Rust checks, outside the linked suite. It provides no
owner authorization, persistence, journal write, or callable action.

The [retained P33 context gate](accept-retained-sole-ascii-context.mjs)
now compares the newly supported exact-pair selection to its original
stock one-file receipt and refuses the adjacent three-grant request.
The old gate stopped at the obsolete two-grant denial. The corrected
gate ran on the same executable; the original fixture is unchanged.

The linked suite is not a claim that the entire Cargo unit suite passes.
An inherited `refuse_invalid_scope_or_pattern_before_read` assertion in
`released_search_context.rs` expects a boolean `ignoreCase:true` to be
invalid for one exact ordinary file, even though that single-file mode
was already supported and verified before P60. The assertion fails on
the unchanged P59 module as well. It needs updating without removing
the supported feature. No whole-app, upgrade, or Windows/macOS parity
is certified.
