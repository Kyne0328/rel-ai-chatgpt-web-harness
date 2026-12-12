# Backend cutover maturity

The denominator is **101 tagged public tool/action bindings in 16 families**. Each
binding is counted once at its highest verified stage. These stages are cumulative:
higher stages require evidence for every earlier positive stage. These counts apply
only to the last fully verified candidate and binary pinned in
`binding-maturity.json`, not automatically to the current Git HEAD.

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

## Hard-cutover scoreboard

This ledger is the primary cutover scoreboard. The current score is **Stage 2 /
101: 0 / 101**. The generated report records 15 bounded Stage-1
implementations, 86 unverified bindings, and no Stage-2 receipt. A Rust helper,
WASM projection, direct service invocation, synthetic fixture, candidate-only
package, or passing platform package check does not change that score.

Every promotion follows this order:

1. Implement the canonical Rust action.
2. Switch the real production caller.
3. Verify the installed production default through `tools/call`.
4. Delete the superseded Node/Electron owner.
5. Delete obsolete fallbacks, tests, configuration, staging code, and
   dependencies.
6. Add the exact receipt and regenerate this ledger.

Until the Stage-2 receipt exists, `relai_read:default` remains Stage 1 even
where bounded Rust read implementations exist. The report is pinned to the
candidate in `verified-build.json`; a newer checkout is not silently promoted.
Use the `--head` comparison described below and re-run the installed default
gate before changing the pinned candidate.

### Current production ownership boundary

The ownership table is deliberately separate from the 101 score. It records
what still has to move; it is not evidence for a Stage-2 promotion.

| Area | Current owner or release role | Required hard-cutover action |
| --- | --- | --- |
| MCP bindings | Node handlers remain the production owner for unverified rows; only the 15 linked rows have bounded Rust implementations | Switch one whole public action through the installed Rust service, then remove its Node owner and fallback before promoting its row |
| Local service | `bin/rel-ai-mcp-http.js`, `scripts/stage-node-service-resources.mjs`, `scripts/verify-node-service-resources.mjs`, and `vendor/node-runtime/**` remain in native service packaging | Transfer each service responsibility to `relai-mcp`, verify the installed path, then delete the Node entrypoint, runtime resources, stager/verifier, and dependencies that no longer have a caller |
| Windows release | Rust generates `latest.yml` for the ordinary Windows release. Electron still builds the NSIS installer, sibling block map and portable EXE and owns the installed update client. Native Windows packaging is separate. | Switch the normal release producer and updater ownership only after native installed replacement and every required public action are verified |
| Linux release | Rust generates `latest-linux.yml` from the final AppImage. Electron still builds the AppImage and owns the installed update client. Native Debian is a separate Rust release role. | Verify the existing client can upgrade to the native AppImage and that the native client can install the next update before replacing the Electron AppImage and client. |
| macOS release | The ordinary macOS release job builds Rust/Tauri DMGs for both architectures; its native bundle still stages the Node runtime and `rel-ai-mcp-http.js` service | Keep the Rust desktop owner, then transfer the bundled service responsibilities to `relai-mcp` before deleting Node service resources and Electron compatibility paths |

**This ledger update deletes no runtime owner, fallback, test, configuration, or
dependency.** A docs-only scoreboard change is not a production route switch.
Those deletions belong in the corresponding action commit and must be listed
with their installed verification receipt.

## Reproduce and update

Regenerate the committed report and run its checks from the repository root:

```sh
python3 -B scripts/binding-maturity.py report \
  docs/cutover/tagged-bindings.json docs/cutover/verified-build.json \
  docs/cutover/binding-maturity.json
python3 -B scripts/test_binding_maturity.py
```

To compare the current checkout with the evidence, add `--head .` to the report
command and write to a temporary output instead of the committed report. This
read-only Git check adds the exact HEAD, separately names the last verified
candidate, and labels a different HEAD **not reverified**. Counts still apply to
the pinned candidate. It checks the commit ref, not worktree edits; it is not
an attestation contained in the commit that it describes.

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

Stage 2 and every higher stage require the exact installed dispatch to name its
canonical `implementationCrate` (at `crates/<name>`). The Stage 2 receipt pins
the guard output as `canonicalClosureSha256`; store that JSON alongside other
receipts at `receipts/<sha256>.json`. Regeneration replays
`scripts/check-canonical-rust-closure.py` in the exact verified candidate checkout
(`--closure-checkout <checkout>`, defaulting to `--head <checkout>`), checks the
observed input hashes against that Git commit, and requires the same passing
receipt. A direct or transitive staging dependency or a cross-source import
blocks promotion even if the crate builds or the installed call succeeds.

### Separately verified local npm candidate

Commit `51ad43f57dbf9d0a2cd55ae489ea0cee152d18a9` has a bounded
`relai_changes:replay` implementation in the optional Linux x64 stdio
package. The actual npm-installed default CLI matched the stock receipt
for an issuer-created saved review, rejected a changed digest, and denied
a malformed ID and an unconfigured workspace. Two calls reached the
pinned Rust helper, with zero calls to the JS verifier; the standard
package made zero helper calls and two JS verifier calls. The Rust helper
SHA-256 was `288c0fa5644c0c3feb792d8058f090b1a4cf71a23738949f479ff768ab7c0f3c`.

This is evidence for that exact candidate and optional local route, not
for the entire Changes binding, a shipped installer, or a higher stage
in the generated report above.
