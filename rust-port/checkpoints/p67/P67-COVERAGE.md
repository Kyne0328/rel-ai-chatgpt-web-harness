# Backend and MCP evidence at P67

| Coverage | Released public action bindings |
| --- | ---: |
| Current bounded positive evidence | 14 |
| Earlier bounded evidence only | 11 |
| Not established in this ledger | 76 |
| Full release parity certified | 0 |

The current 14 are Snapshot (1), Read (1), Search (2), and Inspect (10).
The [action ledger](p67-binding-ledger.json) lists all 101 entries,
labeled individually and pinned to the verified Linux binary. A new test
case for an already-counted action does not add an action to the total.
A discovery response or an expected refusal does not count as a success.

These checks do not certify whole-app parity, upgrades from real 1.3.0
data, or Windows/macOS packaging.
