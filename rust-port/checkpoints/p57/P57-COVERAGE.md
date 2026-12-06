# Backend and MCP evidence at P57

| Verification status | Released public action bindings |
| --- | ---: |
| Current bounded positive evidence | 14 |
| Earlier bounded evidence only | 11 |
| Not established in this ledger | 76 |
| Full release parity certified | 0 |

The denominator is the 101 bindings in the released registry. P57
strengthens existing actions, rather than adding a binding. The
[P53 routing audit](../p54/P53-ROUTING.md) explains the difference
between being wired and being verified. [P54](../p54/P54-COVERAGE.md)
added the first limited ordinary Implementation handler.

The rebuilt Linux backend passed **145 required checks**. The
[machine-readable ledger](p57-binding-ledger.json) pins the tested binary.
The [lifecycle fold](PROCESS-LIST-LIFECYCLE.md) passed six new and five
retained standalone Rust checks, which are not part of the 145 or MCP
parity. A trusted roster producer is still missing. No full app,
upgrade, or Windows/macOS readiness is asserted.
