# Backend/MCP evidence at P55

| Verification status | Released public action bindings |
| --- | ---: |
| Current bounded positive evidence | 14 |
| Earlier bounded evidence only | 11 |
| Not established in this ledger | 76 |
| Full release parity certified | 0 |

The denominator is the 101 public action bindings from Rel.AI 1.3.0, not
lines of code, test requests, or files in the Rust backend. The [P53
routing audit](../p54/P53-ROUTING.md) separates callable routes from test
coverage. P54 added the first scoped Implementation route; P55 expands
existing actions rather than registering another one.

The rebuilt Linux backend passed all 134 required checks. The
[machine-readable ledger](p55-binding-ledger.json) pins the tested
executable. It does not establish full application, Windows/macOS,
or upgrade parity.

The separate [Process List feasibility check](PROCESS-LIST-BLOCKER.md) runs the **released** read
projection over generated retained records. It does not establish a Rust
Process List action. Rust still needs an owner- and workspace-scoped
process roster before a truthful implementation is possible.
