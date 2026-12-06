# Bounded backend/MCP evidence at P52

The [P51 inventory](../p51/P51-COVERAGE.md) counted 101 public tool/action
bindings across 16 families. This update adds the first ordinary scoped
affirmative proof for `relai_inspect:architecture` in the inventory.
The [tagged comparison](accept-architecture-workflow.mjs) verifies module
labels, file and test-file counts, languages, and filename entry hints for
the common exact source set. It does not establish manifest, graph, or
workspace-wide parity.

| Evidence class | Distinct bindings |
| --- | ---: |
| Current bounded affirmative evidence | 13 |
| Earlier bounded affirmative evidence only | 11 |
| No affirmative evidence established by these ledgers | 77 |

P52 ran six additional checks on the unchanged P51 Linux executable.
The earlier 110 checks were run on that exact build; they are not a new
test run. None of the 101 bindings is certified as fully ported by this
inventory. The ordinary Git diff and Diagnostics gaps remain open.
