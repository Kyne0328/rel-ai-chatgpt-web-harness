# Backend and MCP evidence at P56

| Evidence status | Released public action bindings |
| --- | ---: |
| Current bounded positive evidence | 14 |
| Earlier bounded evidence only | 11 |
| Not established in this ledger | 76 |
| Full release parity certified | 0 |

The released registry has 101 bindings. P56 strengthens existing Inspect,
Search, Snapshot and Read evidence; it does not add a callable action.
The [P53 routing audit](../p54/P53-ROUTING.md) records which actions were
wired separately from their test outcomes, and [P54](../p54/P54-COVERAGE.md)
adds the first limited ordinary Implementation handler.

The rebuilt Linux backend passed **140 required checks**. The
[machine-readable ledger](p56-binding-ledger.json) pins the exact service.
The internal [Process List projection](PROCESS-LIST-PROJECTION.md) passed
five standalone Rust tests, compared three shared facts with a seven-check
isolated stock run, and is not counted as a service or MCP parity result.
No upgrade, Windows/macOS, or whole-app parity is certified here.
