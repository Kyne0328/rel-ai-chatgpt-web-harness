# Backend cutover maturity

The denominator is **101 tagged public tool/action bindings in 16 families**. Each
binding is counted once at its highest verified stage. These stages are cumulative:
higher stages require evidence for every earlier positive stage.

| Stage | Requirement | Exactly at stage | Confirmed at this stage or above |
| --- | --- | ---: | ---: |
| 0 | Unimplemented, verified explicitly | 0 | 15 |
| 1 | Rust implementation exists | 15 | 15 |
| 2 | Production route uses Rust | 0 | 0 |
| 3 | Positive production-shaped smoke passes | 0 | 0 |
| 4 | Differential parity passes | 0 | 0 |
| 5 | Production-certified | 0 | 0 |

**86 bindings are unverified**, not confirmed absent. Stage 0's cumulative
column excludes unverified rows. The 15 stage-1 rows have positive, bounded
implementation evidence on the linked Linux cutover base. They do not imply
complete action coverage, production routing, production smoke, or parity.
The separate bounded inventory has 15 current, 11 prior-only, and 75
not-established rows. Catalog entries, negative fixtures, and prior-only
witnesses do not promote a binding.

## Reproduce and update

Regenerate the committed report and run its checks from the repository root:

```sh
python3 -B scripts/binding-maturity.py report \
  docs/cutover/tagged-bindings.json docs/cutover/verified-build.json \
  docs/cutover/binding-maturity.json
python3 -B scripts/test_binding_maturity.py
```

`inventory <stock-tag-checkout> <output>` extracts only public binding names
from the pinned v1.3.0 Git object, including the dynamically exposed Inspect
bindings. It does not run the stock service. `archive-linked <bounded-ledger>
<linked-verification> <rust-service-binary> <candidate-commit> <output>`
checks that the bounded ledger and combined run reference the measured binary
and that each current positive witness passed in that run. The archive keeps the
inputs' hashes and the witness names; it does not include binaries or test data.

Stages 2–5 require distinct CI receipts, not a promotion based on fixture
counts. An optional `--milestone-index <path>` adds exact-candidate CI receipts
to the report. The JSON index has `evidenceVersion: 1`, `stockTagCommit`,
`candidateCommit`, `linuxServiceSha256`, and a `bindingMilestones` array.
An entry names the `binding`, numeric `stage`, stage `kind` from the script,
`gate`, and `receiptSha256`. Its receipt lives alongside the index at
`receipts/<sha256>.json` and declares the same tag, candidate, binary, binding,
stage, kind and gate, with `passed: true`. The generator validates receipt
digests and continuity of evidence. CI must still establish that each receipt
came from an approved check of its claimed milestone.

Stage 2 also requires a measured `productionDispatch` object in the receipt:
`entrypoint: "installed-production-default"`, `method: "tools/call"`,
`transport` ("stdio" or "streamable-http"), the observed `routedBinding`,
`handler: "rust"`, the measured `serviceSha256`, `usedLegacyFallback: false`,
and the measured `releaseArtifactSha256`. Record these from a CI run that calls
the installed release through its default entrypoint. Moving a source or
process-record file, inspecting a catalog, invoking an internal helper, or
running the service directly does not prove production routing.
