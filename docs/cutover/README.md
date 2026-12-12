# Backend cutover maturity

The denominator is **101 tagged public tool/action bindings in 16 families**. Each
binding is counted once at its highest verified stage. These stages are cumulative:
higher stages require evidence for every earlier positive stage. These counts apply
only to the last fully verified candidate and binary pinned in
`binding-maturity.json`, not automatically to the current Git HEAD.

| Stage | Requirement | Exactly at stage | Confirmed at this stage or above |
| --- | --- | ---: | ---: |
| 0 | Unimplemented, verified explicitly | 0 | 7 |
| 1 | Rust implementation exists | 0 | 7 |
| 2 | Production route uses Rust | 7 | 7 |
| 3 | Positive production-shaped smoke passes | 0 | 0 |
| 4 | Differential parity passes | 0 | 0 |
| 5 | Production-certified | 0 | 0 |

**94 bindings are unverified**, not confirmed absent. This build has seven
current bounded Rust witness rows, 22 prior-only rows, and 72 not established.
Earlier builds retain their own indexes, including the first six milestones.
Earlier positive results do not transfer to a new executable.

## Hard-cutover scoreboard

**Stage 2: 7 / 101.** The verified bindings are `relai_read:default`,
`relai_snapshot:default`, `relai_search:text`, `relai_exec:default`,
`relai_process:list`, `relai_changes:replay` and `relai_work:history`
on the normal Linux x64 Debian release role at commit `634dcb38eb791bfb2ae04ab2651ba7445e6f771e`.
[Hosted build, upgrade and fresh install](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/48939976557/job/150522297400)
used the same `--release` and `--inspect --sbom-out` paths as the release
workflow. No package was published. This is not a claim about other OSes,
the separate npm artifact, the developer CLI, or certification.

* On both installs, authenticated `tools/call` probe 13 matched the requested
  line and the full-file digest. Probe 40 listed the expected project source
  without the excluded binary or private fields. Probe 50 inferred text
  Search and matched the exact file, line and text without truncation.
  Probe 26 ran `/usr/bin/cat` under Work, verified the exit code and stdout
  length, then probe 27 read back the exact requested bytes from the
  retained output. Probes 70 and 71 listed the configured project and the
  fresh Work. Both correctly reported zero processes without leaking the
  private manager roster or observation metadata. Probe 64 saved a review.
  After the file changed, probes 60 and 61 replayed the original diff and
  digest with explicit workspace and inferred Work scope, respectively.
  The changed file remained untouched. Probes 80 and 81 paged the two real
  Work IDs exactly once. Probe 82 returned only the requested Work's
  activity, including its successful start, without private fields.
  Probes 63 and 88 rejected unauthenticated Replay and History calls.
* The complete installed proof joined the independently measured ELF and
  archive to the app's unique, drained child dispatches. It covers direct,
  retained and nested Compose Read, artifact issue and `resources/read`,
  restoration and first-use workspace binding with inline Work progress.
  Snapshot ran both independently and with a workspace inferred from Work.
  Text Search also handled Work-scoped regex context with a file digest,
  nested Compose and batched queries. The same app refused all seven actions
  when the canonical executable was withheld, without falling back.
  The Work scope and plan remained unchanged.
* Under the shipped service's `resources/`, the archive omits
  `src/bridge/readCursor.js`, `src/bridge/readSelection.js` and
  `bin/relai-native/read-selection/project.wasm`. Import-free refusal stubs
  replace the effect bodies in `src/bridge/legacyRead.ts` and
  `src/artifactResources.js`. No compiled legacy Read copy is present.
  For Snapshot, the package omits `src/bridge/snapshotManifests.js` and
  replaces `src/bridge/snapshot.js` with an import-free refusal stub.
  For text Search, the package omits the five legacy text bridges listed in
  its receipt and the separate ranking WASM. Semantic Search remains separate.
  For Exec, the service replaces `src/bridge/execOwner.js` with a direct
  export of the installed adapter. It removes the old isolated-command
  functions from `src/isolatedExecution.js` and the fallback receipt classifier
  from `src/tools/workHistoryProjection.js`. Shared setup, cleanup and history
  functions remain. For Process List, an import-free refusal stub replaces
  `src/bridge/legacyProcessList.js`. The Process Manager still supplies its
  live roster. Rust validates the observation, selects the authorized rows
  and formats the public list. For Replay, import-free refusal stubs replace
  `src/legacyReviewReplay.js` and `src/bridge/legacyNativeReplay.js`.
  The archive omits `src/bridge/reviewReplayChecksum.js` and
  `bin/relai-native/review-replay/project.wasm`. The checkpoint issuer
  remains a separate action. The Work History adapter calls the canonical
  service. The archive omits `src/tools/history.ts`, `src/tools/history.runtime.js`
  and `src/tools/legacyHistoryProjection.js`. Other platform roles still
  need shared sources.
* The [measured job lines](receipts/2fd79d6fbe96ecbe6cde6045e819db22450daae34fedc7b67a3aa00c6cb9f348.json)
  retain the emitted crate name. All seven milestones resolve it to
  `crates/relai-mcp` using the verified Cargo manifest and closure.

Every promotion follows this order:

1. Implement the canonical Rust action.
2. Switch the real production caller.
3. Verify the installed production default through `tools/call`.
4. Delete the superseded Node/Electron owner.
5. Delete obsolete fallbacks, tests, configuration, staging code, and
   dependencies.
6. Add the exact receipt and regenerate this ledger.

A newer checkout is not silently promoted. Use the `--head` comparison
below and repeat the installed default gate before advancing the pin.

### Current production ownership boundary

The ownership table is deliberately separate from the 101 score. It records
what still has to move; it is not evidence for a Stage-2 promotion.

| Area | Current owner or release role | Required hard-cutover action |
| --- | --- | --- |
| MCP bindings | Canonical Rust owns Read, Snapshot, text Search, Exec, Process List, Changes Replay and Work History in the verified Linux DEB. Node still brokers authentication, Work settlement and the HTTP transport. | Verify each following whole action and remove its previous owner before recording a milestone. |
| Local service | `bin/rel-ai-mcp-http.js`, `scripts/stage-node-service-resources.mjs`, `scripts/verify-node-service-resources.mjs`, and `vendor/node-runtime/**` remain in native service packaging | Transfer each service responsibility to `relai-mcp`, verify the installed path, then delete the Node entrypoint, runtime resources, stager/verifier, and dependencies that no longer have a caller |
| Windows release | Rust generates `latest.yml` for the ordinary Windows release. Electron still builds the NSIS installer, sibling block map and portable EXE and owns the installed update client. Native Windows packaging is separate. | Switch the normal release producer and updater ownership only after native installed replacement and every required public action are verified |
| Linux release | Rust generates `latest-linux.yml` from the final AppImage. Electron still builds the AppImage and owns the installed update client. Native Debian is a separate Rust release role. | Verify the existing client can upgrade to the native AppImage and that the native client can install the next update before replacing the Electron AppImage and client. |
| macOS release | The ordinary macOS release job builds Rust/Tauri DMGs for both architectures; its native bundle still stages the Node runtime and `rel-ai-mcp-http.js` service | Keep the Rust desktop owner, then transfer the bundled service responsibilities to `relai-mcp` before deleting Node service resources and Electron compatibility paths |

The installed package change, not this report, removes the old effects.
The claim applies only to the normal package and entrypoint tested above.

## Reproduce and update

Regenerate from the stored receipts and a clean checkout of the measured
commit. In a shallow clone, obtain that commit first. Use an existing exact
checkout for `RELAI_VERIFIED_CHECKOUT` or create one as follows:

```sh
export RELAI_VERIFIED_CHECKOUT=../relai-cutover-verified
verified=$(python3 -c "import json; print(json.load(open('docs/cutover/verified-build.json'))['candidateCommit'])")
git worktree add --detach "$RELAI_VERIFIED_CHECKOUT" "$verified"
python3 -B scripts/binding-maturity.py report \
  docs/cutover/tagged-bindings.json docs/cutover/verified-build.json \
  docs/cutover/binding-maturity.json --milestone-index docs/cutover/milestones.json \
  --closure-checkout "$RELAI_VERIFIED_CHECKOUT"
python3 -B scripts/test_binding_maturity.py
```

The archived verification index uses the packager, extracted archive,
installed executable and per-request descriptor measurements from the
hosted job. The job did not upload DEB bytes. Regeneration checks the
recorded hashes and replays the exact source closure; it does not rebuild
or remeasure the hosted binary locally.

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

### Separate Linux x64 npm check

The [installed npm run](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/48940437101/job/150523824373)
at `cc7b6c0c309a32f8ac0c438599b6044b57e856f1` verified eight stdio and
two HTTP History calls, plus two Replay calls per transport. All 14 used
Rust without fallback. Each binding refused a missing owner. This is
independent evidence, not the binary or package used in the Debian ledger.

- Tarball SHA-256: `d1de227793fb7f36ee93e8ed758b05daef710ad0971cdd9c3230c3024cac97e2`
- Service SHA-256: `d8f2863540e8fde13c3b11d50e6d2d96ee2a8fdd492cfa44ab3078e1c4074399`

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
