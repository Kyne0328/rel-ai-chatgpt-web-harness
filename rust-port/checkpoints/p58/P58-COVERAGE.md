# Backend and MCP evidence at P58

| Verification status | Released public action bindings |
| --- | ---: |
| Current bounded positive evidence | 14 |
| Earlier bounded evidence only | 11 |
| Not established in this ledger | 76 |
| Full release parity certified | 0 |

The 101 public bindings come from the released registry. P58 strengthens
existing Inspect, Search, Snapshot and Read behavior and evidence without
adding another binding. The [P53 routing audit](../p54/P53-ROUTING.md)
and [first limited Implementation handler](../p54/P54-COVERAGE.md)
remain the route baseline.

The rebuilt Linux service passed **151 required checks**. The
[machine-readable ledger](p58-binding-ledger.json) pins the exact tested
binary. A confirmed refusal does not count as an affirmative action.
Process List still needs a [trusted lifecycle owner](PROCESS-LIST-OWNER.md).
No whole-app, upgrade, or Windows/macOS readiness is certified.
