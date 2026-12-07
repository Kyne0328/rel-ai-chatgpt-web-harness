# Backend and MCP evidence at P85

| Coverage | Released public action bindings |
| --- | ---: |
| Current bounded positive evidence | 15 |
| Earlier bounded evidence only | 11 |
| Not established in this ledger | 75 |
| Full release parity certified | 0 |

The current 15 are Snapshot (1), Read (1), Search (2), and Inspect (11).
The [action ledger](p85-binding-ledger.json) lists all 101 entries,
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

## Where the unestablished actions are

| Released family | Total | Current bounded | Earlier bounded only | Unestablished |
| --- | ---: | ---: | ---: | ---: |
| File and source inspection: Snapshot, Read, Search, Inspect | 15 | 15 | 0 | 0 |
| Work, Edit, Changes | 22 | 0 | 11 | 11 |
| Browser, UI, Desktop, Computer | 51 | 0 | 0 | 51 |
| Compose, Exec, Process, Validate, Publish | 13 | 0 | 0 | 13 |

These groups explain the remaining inventory. They are not statements that
all behaviors within a counted action work, or that an unestablished action
has no Rust implementation. The current release gates are predominantly
safe, read-only file and source inspection workflows.

The ledger's `newLinkedBackendWorkflowGates` records this group's new
acceptance gates separately. Passing those gates improves the existing
workflows listed in the checkpoint but does not count additional public
MCP action bindings.

The Snapshot order case matches the relative order of readable labels.
The release lists one misnamed binary with a `.txt` extension in the
retained fixture; the Rust port still reports its existing binary skip.
These checks do not claim that file classification is identical.

Seven of the prior-only entries are Work actions. Their recorded positives
come from older, isolated acceptance runs. The current Linux runner does
not re-verify them through a normal released client setup. A separately
authorized Work-only attachment also does not establish parity for the
default file-granted client, so their status is unchanged.
