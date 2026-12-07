# Backend and MCP evidence at P74

| Coverage | Released public action bindings |
| --- | ---: |
| Current bounded positive evidence | 15 |
| Earlier bounded evidence only | 11 |
| Not established in this ledger | 75 |
| Full release parity certified | 0 |

The current 15 are Snapshot (1), Read (1), Search (2), and Inspect (11).
The [action ledger](p74-binding-ledger.json) lists all 101 entries,
labeled individually and pinned to the verified Linux binary. A new test
case for an already-counted action does not add an action to the total.
A discovery response or an expected refusal does not count as a success.

These checks do not certify whole-app parity, upgrades from real 1.3.0
data, or Windows/macOS packaging.

## Git review entry point

The ordinary MCP Git diff case is still not current positive coverage.
The private local review consumer is not proof of an end-to-end product
route. The retained linked ordinary-session check continues to verify
that file grants do not confer Git review access.

Each current ledger row names the specific linked gates checked on this binary.
The generator refuses to re-pin a row if any of its named gates is missing.

Inspect Diagnostics only verifies the no-target language-count projection
on a mixed-language exact file grant. It does not infer missing commands or
providers, does not inspect manifests, and never starts diagnostics.
