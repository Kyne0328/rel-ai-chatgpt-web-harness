# Backend cutover maturity

The denominator is **101 tagged public tool/action bindings in 16 families**. Each
binding is counted once at its highest verified stage. These stages are cumulative:
higher stages require evidence for every earlier positive stage. These counts apply only to the exact verified candidates, release inputs and
platform-specific Rust effect owners pinned in `binding-maturity.json` and its
content-addressed receipts, not automatically to the current Git HEAD.

| Stage | Requirement | Exactly at stage | Confirmed at this stage or above |
| --- | --- | ---: | ---: |
| 0 | Unimplemented, verified explicitly | 0 | 101 |
| 1 | Rust implementation exists | 0 | 101 |
| 2 | Production route uses Rust | 101 | 101 |
| 3 | Positive production-shaped smoke passes | 0 | 0 |
| 4 | Differential parity passes | 0 | 0 |
| 5 | Production-certified | 0 | 0 |

**Stage 2: 101 / 101.** The same candidate commit
`82fddee3b2738b5231d4310f5b9f31d85e2290f7` passed both platform-specific
installed tests. The [Debian release job](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/51982931734/job/160723357440)
reverified **all 84 existing Linux Rust-owner bindings** in a fresh installation
and a stock Electron upgrade, using the same Linux release-input archive
(SHA-256 `cf8aeb10d8e8cf1eecbf0052cc6efe7c5579601ad4c4550341e047a1c3513a28`)
and Rust service
(SHA-256 `5355d910037290cdf710f46bca210b296d0cb283931d1affcae39e0c15419480`).
The [installed Windows native desktop job](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/51982931699/job/160723357376)
verified **all 15 previously unverified `relai_computer` actions** against
actual native Rust effects on an isolated WinForms fixture, plus **both
`relai_desktop` clipboard actions** through a child-bound Rust named pipe.
The exact installed/tested Windows NSIS archive is SHA-256
`05999a47adc20f2028722992de71fc336280a83d9b0e77a0118cb4bc2cd184b0`,
its native desktop executable is
`d4f8631330a96bf96b2dd94b7e5cce511ce64c31849fdb6361c5d0ad2666a2e8`,
and its bundled MCP executable is
`c49fcf8eddf54938ace997e391658433f2cde7a5774312849246d9a2b2e33250`.

**Platform boundary:** Windows desktop effects are executed by Rust, but
public HTTP/MCP admission, Work state, application approval and scheduling
still pass through the existing Node service. The new `windows_current` evidence
proves the installed OS-effect owner, not a completely Node-free application.
It does not claim Stage 3 positive-smoke maturity, differential Stage 4 parity,
Stage 5 certification, or a published release. Source closure, exact 17-action
selectors, fixture source digests, hashes and same-candidate Linux continuity
are checked by `scripts/binding-maturity.py` and recorded in
`windows-native-effects.json` and immutable `receipts/` evidence.

## Earlier 84-binding milestone

**Stage 2: 84 / 101.** On the normal Linux x64 Debian release role, commit
`2066f3bf63e5bddf1033fca0c52de9a106b8d4d4` reverified the previous 83 bindings
and transferred `relai_desktop:launch_application` to the canonical Rust owner.
The [hosted Debian job](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/50802963370/job/156781484060) observed 201 request-to-binding associations
in each of a fresh install and a stock Electron upgrade on the same release-input DEB:

- Release input SHA-256: `3aa02b17f9de3a40132d6f13832781cf1522c8f2fd3b269c8397eca0d93691aa`
- Canonical Rust service SHA-256: `068a98af18e25746f3decb6cffcf5e4fe1274c7d821ccb8404b8d088d0e19d67`

Authenticated `tools/call` probe 831 launched an inert bare desktop ID under
Work-inferred scope. Independent probe 832 used a second ID with the
`.desktop` suffix. Both used one root-owned stock `gtk-launch` invocation
and one observed inert effect, with Rust dispatch and no legacy fallback.
Missing/wrong bearer, invalid IDs, an unregistered application, and a withheld
canonical owner produced no success receipt or effect. The extracted and
installed Debian payload replace `src/desktop/launchApplicationOwner.js`
with the Rust adapter export and omit `src/desktop/legacyLaunchApplication.js`.
Success requires a zero exit from the fixed helper; this does not claim
a window appeared or that a user application stayed alive.

The [separate Linux npm job](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/50802963275/job/156781483581) covered 80 bindings on stdio and
authenticated HTTP. None of the four Debian desktop actions is an npm role.
The [separate stock CI run](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/50802963316) had passed its source,
macOS lifecycle, macOS DMG and packaged Linux jobs; its packaged Windows job
was still in progress when these receipts were frozen.
The scoped Debian evidence is not Windows certification. No release was published.

At that earlier checkpoint, **17 bindings remained unverified**, not confirmed absent. The
[previous 83-binding build index](receipts/1706e967220eb593c1a2e09181ae86b72178d2d7d18d6d584ced17e966565acf.json) and its receipts are preserved.

## Earlier 83-binding verification

**Stage 2: 83 / 101.** On the normal Linux x64 Debian release role, commit
`600fcd697d0e0e6571a10944a658f6152a99346f` reverified the previous 82 bindings
and transferred `relai_desktop:open_path` to the canonical Rust owner.
The [hosted Debian job](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/50797279694/job/156762237662) observed 199 request-to-binding
associations in each of a fresh install and a stock Electron upgrade, on
the same release-input DEB:

- Release input SHA-256: `e8cee1cbdd9794c26670b76c11c37b940e268f1f37804316178f7ff7a312fd1a`
- Canonical Rust service SHA-256: `9138fe0315f222fc718ccb094ee2384bc290c27affbf50c7d22ad5f9c6af0749`

Authenticated `tools/call` probe 821 opened the original in-workspace file alias
under Work-inferred scope. Independent probe 822 opened a directory. Both used
one inert stock system association with Rust dispatch and no legacy fallback.
Missing and incorrect bearer, traversal, and the withheld canonical owner
produced no desktop effect. The installed payload replaces
`src/desktop/openPathOwner.js` with the Rust adapter export and omits
`src/desktop/legacyOpenPath.js`. Success means the fixed helper started;
it does not claim immutable identity after the downstream application
resolves the pathname. No portal selection or actual user application was used.

The [separate Linux npm job](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/50797279487/job/156762238022) covered 80 bindings on stdio and authenticated
HTTP; none of the three Debian desktop actions is an npm role. The separate
[stock packaged Windows job](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/50797279494/job/156770402564)
timed out in its native OCR occluder fixture. That job was not green and is
not evidence for this Linux Debian ownership result. No release was published.

**18 bindings remain unverified**, not confirmed absent. The
[previous 82-binding build index](receipts/9cb19a72e18a086e7173ac7321004b7d28bbdf0664a8e0bd25740c33987a4d36.json) and its receipts are preserved.

## Earlier 82-binding verification

**Stage 2: 82 / 101.** On the normal Linux x64 Debian release role, commit
`fd93a933e2de3b374fd34ded9b341f950d433117` reverified the previous 81
bindings and transferred `relai_desktop:reveal_path` to the canonical Rust owner.
The [hosted Debian job](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/50711079668/job/156481513855)
observed 197 request-to-binding associations in each of a fresh install and
a stock Electron upgrade, all on the same release-input DEB:

- Release input: `13d29384ac1c4df593b6c18fed69e268598a6bcd08160cd8d3c740dac1676192`
- Canonical Rust service: `4d6ef776de0e22bd3379159706d5b66e2ea382da2c0c5fb6f25ab35dedfa8538`

Authenticated `tools/call` probe 804 selected an inert directory once through
FileManager1 after detecting an older portal. Probe 805 inferred the workspace
from Work and used the compatible portal to select the exact held file
descriptor. Missing or incorrect bearer, traversal, an outside symlink and a
withheld canonical owner produced no desktop effect. The verified release
payload replaces `src/desktop/revealPathOwner.js` with the installed Rust adapter
export and omits `src/desktop/legacyRevealPath.js`.

The separate Linux npm gate still covers the prior 80 bindings on stdio and
authenticated HTTP. Neither Debian Open URI nor Reveal is an npm role. No
release was published and no other OS or release role is certified here.

**19 bindings are unverified**, not confirmed absent. The bounded ledger has
82 current witnesses, no prior-only rows, and 19 not established. The
[previous 81-binding build index](receipts/5763a1c3d2a23d93f0400e349b0cf17688cc83eb66fbc4831d978213cdc49a0f.json),
its Open URI evidence and earlier receipts are preserved.

## Earlier 70-binding verification

**Stage 2: 70 / 101.** On the normal Linux x64 Debian release role, commit
`b5a3a3ea94c0ff9c224c917c69c6439151387877` verified these bindings:

| Public tool | Verified action |
| --- | --- |
| `relai_read`, `relai_snapshot`, `relai_exec`, `relai_compose`, `relai_edit` | `default` for each |
| `relai_search` | `text`, `semantic` |
| `relai_process` | `list`, `start`, `read`, `write`, `stop` |
| `relai_changes` | `replay`, `checkpoint`, `diff`, `tidy_plan`, `tidy_run`, `restore` |
| `relai_work` | `begin`, `finish`, `complete`, `history`, `result`, `status`, `plan`, `context`, `stop`, `cancel`, `goal_status`, `goal_pause`, `goal_stop`, `goal_resume`, `goal_update` |
| `relai_inspect` | `diagnostics`, `symbol`, `hover`, `references`, `definition`, `implementation`, `impact`, `related`, `trace`, `audit`, `architecture` |
| `relai_validate` | `diagnostics`, `checks`, `http` |
| `relai_browser` | `status`, `tabs`, `close_tab`, `navigate`, `handoff` |
| `relai_computer` | `status`, `displays`, `stop`, `approve_app`, `revoke_app` |
| `relai_ui` | `start`, `stop`, `viewport`, `interact`, `snapshot`, `reload`, `screenshot`, `navigate`, `console`, `network` |
| `relai_publish` | `draft_pr`, `commit` (local only), `push` (disposable local proof) |

The [hosted build, upgrade and fresh install](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49878896068/job/153708840858)
used the release workflow's `--release` and `--inspect --sbom-out` paths.
The same release-input DEB passed upgrade and fresh install. Its SHA-256 is
`0eef0384332171e9690b6832084e9cd69891a6a159d41c047f14bd139f3c30af`. The installed canonical
service SHA-256 is `854cd16c7f52294a7f0ae695ceaeb6526b64bede5b9cda5bf71e61bf5af654f4`.
The job also passed the no-SDK clean runtime check on its separate candidate
DEB; that package is not the source of the ownership receipts. No package was
published. The score does not certify another OS, package, entrypoint or later
commit.

* Browser Navigate (680) followed the test redirect on the same surviving tab,
  with the query redacted. Handoff (720) yielded that page to user control.
  Foreign-Work and withheld-owner requests could neither navigate nor change
  control. Resume was an explicit stock call (725) and is not counted here.

* Browser Close Tab (668) closed the admitted active tab and confirmed the
  sibling survived. Foreign Work (669) and the withheld Rust owner (670)
  could not close the target. The npm proof also closes its last owned tab
  and confirms the subsequent no-tab denial.

* UI Network (630 and 631) read and cleared one query-redacted same-origin 404
  in the already-owned browser session. The second read confirmed an empty
  buffer. Wrong Work (638) and the withheld owner (639) did not read it.

* Git Push (490) verified a configured disposable local bare remote, the amended
  branch and its exact upstream. Invalid scope and the same-app missing Rust
  owner were refused; no network remote was contacted by this proof.
* Computer Displays (660 and 661) verified the synthetic approved Xvfb display
  directly and through a stock Batch coordinator. Both paths denied requests
  with the Rust owner withheld, without returning display metadata. This does
  not promote Computer Batch.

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
* Process Start (73) launched an interactive `/usr/bin/cat` under Work.
  Neither the unauthenticated request (498) nor the request without the
  Rust owner (499) created another guest.
* Compose ran a nested Read (14) and a nested text Search (52). Each
  request required two independently pinned children and dispatches:
  one for Compose and one for the selected action. With the owner
  unavailable (19), the response had no calls or outputs.
* Process Read returned the first 1,000 bytes from a running process
  (74), the remaining output under Work scope after the process stopped
  (75), and an empty window at the end without repeating metadata (78).
  The same app denied probe 76 while the Rust executable was unavailable.
* Goal Status matched the stored objective, revision and stopped state
  for a projectless Goal (110) and a workspace-bound Loop (111). Both
  came from public begin and stop calls, not seeded database rows.
  Diagnostics returned exactly one `TS100` warning at `src/fixture.ts:7:3`
  for an explicit workspace (90) and a workspace inferred from Work (91).
  Each call ran a separately observed check. The Work plan did not change.
  For Goal Status and Diagnostics, respectively, the service rejected
  unauthenticated probes 118 and 98 and refused probes 119 and 99 when
  the Rust executable was unavailable.
* Work Result returned the original Exec operation's output reference and
  byte count both with an explicit Work ID (101) and by operation ID alone
  (102). Probe 101 can run before the cursor when Exec returns a pending
  receipt. Status probes 100 and 103 verified a single producer on either
  side of restored Result 102. The service rejected the unauthenticated request
  (108) and denied Result with the Rust owner withheld (109).
* Changes Checkpoint saved one record per request. The explicit workspace
  review (64) included the tracked edit, but the Work-scoped review (66)
  excluded it because it was made outside the task. Each saved payload
  matched its public digest. Neither an unauthenticated request (68) nor
  a request with the Rust owner withheld (67) changed the review shelf.
* Validation Checks ran a single command in the explicit workspace (120)
  and again in the workspace inferred from Work (121). Each call returned
  the expected output and a passing status. A separate probe (122) confirmed
  the Work scope and plan had not changed. The service rejected a request
  without authentication (128) and another with the Rust owner withheld (129).
* Changes Diff returned the tracked edit and review digest (130), excluded
  that unrelated edit from a Work request (131), and distinguished the
  staged version from the working tree (132). The sensitive review (133)
  returned keys and a verified digest without values. No review record
  changed. The app refused both an unauthenticated call (138) and a request
  with no explicit action when the Rust owner was withheld (139).
* Work Status ran 27 times per install. It returned the operation receipt
  without the result body (141), then the matching result and next page
  without repeating the entry (142). The app denied unauthenticated access
  (148) and returned no task or operation data while the owner was withheld
  (22). Work scope and plan matched before and after restoration (17, 140).
* HTTP validation checked the installed app’s own `/health` endpoint by
  workspace (150) and by Work (151). Both returned HTTP 200 and the expected
  final URL. Work scope and plan stayed unchanged (152). The app denied
  unauthenticated access (158) and calls without the Rust owner (159).
* Tidy Plan first returned no candidates (160). After a disposable Work
  edit (162), the inferred call (161) included only the file the session
  owned. Each call created one private 15-minute plan and one journal entry.
  The app denied unauthenticated access (168) and a missing owner (169)
  without changing the plan shelf or journal. Tidy Plan itself changed no files.
* Tidy Run consumed the empty plan (470). The Work-inferred call (471)
  then removed only the session-owned file. Both checked the journal and
  left the ambient file intact. Denials without credentials (478) or the
  executable (479) left the target, both plans and the journal unchanged.
* Restore deduplicated two references to one tracked path (460) and
  inferred the workspace from Work (461). Both restored staged bytes
  rather than HEAD, without changing the index or a neighboring file.
  The app refused both missing credentials (468) and a missing owner (469).
* Work Plan replaced the plan for the original Work at revision 2 (170).
  An identical retry (171) returned the same steps and revision. The app
  denied an unauthenticated replacement (178) and a replacement without
  the Rust owner (179). Work Status confirmed the same plan before and
  after owner loss (17 and 140).
* Inspect Diagnostics inferred the workspace from Work (180). It reported
  `make:Doctor` and `make:lint` in order without running either command.
  Work Status found one Inspect operation and an unchanged plan (181).
  Work Result returned that same operation's completed response (182).
  The Makefile stayed unchanged. The app denied an unauthenticated call
  (188) and a new request without the Rust owner (189).
* Process Write sent two inputs on the same live process (230, 231).
  Process Read checked the exact bytes (232). Process Stop reaped the
  guest (360) and confirmed the terminal duplicate (361) without replaying
  the stop. A withheld owner neither delivered input nor stopped the guest.
* Goal Pause covered a projectless Goal and a bound Loop (190, 191).
  Goal Stop covered running controllers (240, 241) and the paused pair
  (242, 243). Goal Resume used the stored revisions (280, 281). Goal Update
  changed both objectives (300, 301) and activated a Loop from ordinary
  Work (303). Missing-owner requests left state unchanged.
* Work Context returned the requested compact bootstrap (210). Work Stop
  drained one operation, then found no further target and left Work open
  (250, 251). Work Cancel closed a separate Work and preserved the original
  cancellation reason on a duplicate (320, 321).
* Inspect Symbol (220), Hover (260), References by symbol and position
  (270, 274), Definition (290) and Implementation (310) used the installed
  index or language service without modifying the source. For each request,
  the following two probes verified Work Status and the original Work Result.
* Inspect Impact (380) returned the expected seed, definition and call.
  Inspect Related (390) ranked the symbol file with the expected source
  snippets. Work Status (381, 391) found one new operation per action;
  Work Result (382, 392) returned the same completed operations. Neither
  action changed the source. Both denied unauthenticated calls (388, 398)
  and failed closed when the installed owner was absent (389, 399).
* Inspect Trace (370) matched the definition, caller and read order.
  Audit (410) checked a cached graph and diagnostic readiness without
  running a command. Architecture (420) ranked the expected entry point
  and hotspot. Semantic Search (430) ranked the exact symbol file with
  indexed snippets. Each action left its inputs unchanged. Status and
  Result identified the same operation (371/372, 411/412, 421/422, 431/432).
  The app refused unauthenticated probes 378, 418, 428 and 438 and denied
  each action without the owner (379, 419, 429, 439).
* Work Begin ran eleven times per install. A missing credential (448) or
  absent owner (449) left no Work or pending reservation. After restoration,
  Begin (440) created one projectless Work with a sealed revision-one plan.
  Finish closed ordinary Work (351) but recorded only one Loop iteration
  (353). Complete closed that Loop (354) and preserved the first summary
  on retry (355). Rejected calls (356–359) left the Loop unchanged.
* Computer Status returned the configured disabled state (200, 201).
  Browser Status returned an empty authorized inventory (340, 341).
  Neither test operated a device or started a browser. Publish Draft PR
  built two local drafts (330, 331) without changing the repository.
* In a disposable repository without remotes, Commit left HEAD and the
  index unchanged on dry-run (480). With the action inferred (481), it
  committed only the Work-owned path, verified its parent and contents,
  and reconciled the index without touching unrelated staged bytes.
  Missing credentials (488) and the withheld Rust owner (489) left HEAD,
  the index and the fixture unchanged.
* Edit wrote the exact Work-owned fixture for Tidy (162) and local Commit
  (485). Missing credentials (508) and a missing canonical owner (509)
  created no file.
* Computer Stop confirmed the inactive session outcome (510) without
  acquiring a device. Approve App (530) admitted one normalized inert
  session member and Revoke App (536) removed that same member. Missing
  credentials (518, 532, 533) and missing canonical owners (519, 534, 535)
  were refused. No approval was persisted.
* UI Start (521) launched one attributed Chromium process with a private
  temporary profile and served one inert loopback HTTP 200 document. The
  request-bound witness tied the launch to that exact installed service;
  unauthenticated (610) and withheld-owner (611) requests launched neither
  a browser nor a new profile and made no page visit. Viewport (550) measured
  901 by 733 on the same session. Interact (620) clicked once on that page;
  Snapshot (570) confirmed the new accessibility heading without another
  visit. Wrong Work (628) and a withheld owner (629) did not reach the page.
  The compact HTTP response omitted identical request echoes. Stop (520)
  reaped that process and profile; probe 524 found no session. Wrong Work
  (523, 558, 578), a missing Stop credential (528), and withheld owners
  (529, 559, 579) left the browser session intact.
* On that same page, Reload (580) refreshed it once and returned the original
  URL, title and HTTP 200. The fixture recorded two document visits in total.
  Screenshot (590) then returned one bounded PNG MCP image, with no pixels in
  the structured metadata. The image was 901 pixels wide and at least 860
  pixels tall, beyond the 733-pixel viewport. It did not revisit the document.
  Wrong Work (588, 598) and withheld owners (589, 599) did not reach the page.
* Navigate (600) followed one same-origin redirect after Screenshot. The
  same session, Chrome process and profile returned a new title, HTTP 200
  and a URL with its query redacted. Neither a wrong Work (608) nor a
  withheld Rust owner (609) reached the redirect or its destination.
* Console (632) returned the newest two seeded entries from the bounded
  tail of the same owned session, with the URL query redacted, and cleared
  its buffer once. Readback (633) returned zero entries and did not clear
  again. Compact HTTP omitted the empty array while keeping count zero and
  cleared false. Missing credentials (635), wrong Work (636) and a withheld
  canonical owner (637) disclosed no entries. The owned page did not reload.
* Browser Tabs (640) returned both real tabs in order and identified the
  second as active, in the same owned ephemeral session. Wrong Work (641)
  and a withheld owner (642) disclosed no tab inventory. Browser Start
  (644) and Open Tab (645) visited only the two private loopback pages;
  Browser Stop (646) closed the session. These setup and cleanup actions
  did not migrate with Tabs.
* The complete installed proof joined the independently measured ELF and
  archive to 164 Rust dispatches across 162 request IDs per install. Process Start
  returned inline in both cases, so neither needed Result probe 104.
  The proof covers direct, retained and nested Compose Read, artifact
  issue and `resources/read`,
  restoration and first-use workspace binding with inline Work progress.
  Snapshot ran both independently and with a workspace inferred from Work.
  Text Search also handled Work-scoped regex context with a file digest,
  nested Compose and batched queries. The same app refused each
  of the selected actions when its canonical executable was withheld. No legacy
  fallback ran. Work scope and plan were checked on both sides of the denial.
* Under the shipped service's `resources/`, the archive omits
  `src/bridge/readCursor.js`, `src/bridge/readSelection.js` and
  `bin/relai-native/read-selection/project.wasm`. Import-free refusal stubs
  replace the effect bodies in `src/bridge/legacyRead.ts` and
  `src/artifactResources.js`. No compiled legacy Read copy is present.
  For Snapshot, the package omits `src/bridge/snapshotManifests.js` and
  replaces `src/bridge/snapshot.js` with an import-free refusal stub.
  For text Search, the package omits the five legacy text bridges listed in
  its receipt and the separate ranking WASM. Semantic Search uses its own
  installed Rust adapter and indexed provider observations.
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
  `bin/relai-native/review-replay/project.wasm`. The Work History adapter
  calls the canonical service. The archive omits `src/tools/history.ts`, `src/tools/history.runtime.js`
  and `src/tools/legacyHistoryProjection.js`.
* The package replaces `src/bridge/legacyProcessRead.js` with an import-free
  refusal stub. The Process Manager retains lifecycle and log serialization;
  Rust selects and decodes the output. The package omits
  `src/tools/legacyGoalStatus.js`. Rust reads Goal Status and selects
  the permitted Goal changes. The host retains the writer and monitor. The package replaces
  `src/bridge/diagnosticsRunner.js` with a direct export of the installed
  adapter. Rust selects the checks, parses their output and decides the
  result. The host still schedules and cleans up the admitted processes.
* The package omits `src/tools/legacyOperationResult.js`. Its selected
  `src/mcp/installedWorkResultOwnership.js` calls the Rust owner, which
  verifies the requested operation and scope, decides whether to wait and
  selects the result. The host retains the operation store, completion
  notifications and the original response bytes.
* For Changes Checkpoint, the package replaces `src/reviewCheckpointIssuer.js`
  with an import-free refusal stub. Rust enforces the review scope, issues
  the ID and digest, writes the record and returns the public receipt.
* For HTTP validation, `src/bridge/httpProbe.js` re-exports the installed
  adapter. The archive replaces `src/bridge/legacyHttpHealth.js` with an
  import-free refusal stub. The host supplies the configured fetch capability.
  Rust controls redirects, response bounds and the result.
* The package replaces `src/bridge/legacyTidyPlan.js` and
  `src/bridge/legacyTidyRun.js` with import-free refusal stubs. Rust
  publishes and claims each plan and verifies file identity and content
  before deletion. The host retains the Work queue, path policy, Git
  observations and journal writer.
* For Restore, `src/bridge/restore.js` exports only the selected
  `src/mcp/installedRestore.js` adapter. Rust verifies the literal paths
  against the index and decides whether to restore them. The host retains
  authorization and runs the fixed Git commands.
* For Inspect Diagnostics, the package replaces the public Node handler in
  `src/repository/intelligence/publicReadiness.js` with a direct export of
  `src/mcp/installedInspectReadiness.js`. Rust selects readiness commands
  and determines the response. The host supplies index facts, discovered
  commands and language-server inventory. This candidate keeps Audit and
  private path diagnostics separate from the public readiness action.
* For Work Plan, the archive omits `src/tools/legacyWorkPlan.js` and
  selects `src/mcp/installedWorkPlanOwnership.js`. Rust computes the
  replacement or unchanged result. The host retains its authenticated
  Work queue, task-progress writer and completion capability.
* For Work Status, the archive removes `src/tools/legacyWorkStatus.js` and
  selects `src/mcp/installedWorkStatusOwnership.js`. The host retains the
  authorized observation and producer state. Rust selects the operation,
  page, result detail, cursor and allowed workspace information.
* The installed `src/tools/composition.js` only re-exports the adapter
  from `src/mcp/installedCompose.js`. Rust owns the run and nested-call
  decisions. The host retains QuickJS, the authenticated dispatcher and
  opaque argument and result slots.
* For Commit, the installed `src/repo/publicCommit.js` only re-exports
  `src/mcp/installedCommit.js`. Rust selects the paths and directs the
  transaction. The host retains the authenticated Git runner, path policy
  and private index lock. This probe did not push or publish anything.
* For Changes Diff, the package replaces `src/bridge/legacyPublicDiff.js`
  with an import-free refusal stub. The host provides scoped Git observations
  and bounded file prefixes. Rust plans the Diff, enforces review scope,
  redacts sensitive values and computes the review digest and response.
* For Validation Checks, the archive replaces `src/bridge/validation.js`
  with direct exports of the installed adapter and request predicate.
  Rust selects the units and decides the validation result. The host still
  manages the Work queue, scheduled processes and mutation journal.
* The release package also omits `legacyGoalPause.js`, `legacyGoalStop.js`,
  `legacyGoalResume.js`, `legacyGoalUpdate.js`, `legacyWorkContext.js`,
  `legacyWorkStop.js` and `legacyWorkCancel.js` from `src/tools/`, and
  `legacyProcessStart.js`, `legacyProcessWrite.js` and `legacyProcessStop.js`
  from `src/bridge/`.
  The host still holds the Work queue, live process handles, operation
  controllers and input bytes. Rust decides which change is authorized and
  checks the acknowledgement from the existing writer.
* The installed role removes `src/tools/legacyWorkBegin.js` and
  `src/tools/legacyWorkFinish.js`. Rust decides creation, recovery, iteration
  and closure. The host retains reservations, validation evidence, process
  handles and the one authenticated Work writer.
* The package replaces `publicTrace.js`, `publicAudit.js`,
  `publicArchitecture.js` and `publicSemantic.js` in
  `src/repository/intelligence/` with direct exports of installed adapters.
  The former `fusion.js` is absent. The repository worker supplies indexed
  observations. Rust selects the trace, audit, graph and search results.
* Direct exports replace the public Symbol, Hover, References, Definition,
  Implementation, Impact and Related owners in `src/repository/intelligence/`.
  The installed `publicImpact.js` and `publicRelated.js` export only their
  Rust adapters. The repository worker still supplies scoped observations.
  Rust selects the Impact result and ranks Related candidates.
  The package also replaces the Status owners in `src/browser/` and
  `src/computer/`, and the draft owner in `src/repo/publicDraftPr.js`.
  Its `src/browser/tabsOwner.js` exports only the installed Rust adapter.
  The host keeps the owned browser session; Rust checks scope and builds
  the tab inventory. The archive retains no Node fallback for Tabs.
  The former Computer Status renderer can only refuse a call. The host still
  supplies the authenticated index, language service and session observations.
* Direct installed exports replace the selected Edit owner in
  `src/bridge/editOwner.js`, the Stop and session approval owners in
  `src/computer/statusOwner.js`, and UI Start, Stop, Viewport, Interact,
  Snapshot, Reload, Screenshot, Navigate and Console in
  `src/computer/uiStopOwner.js`. The normal installed package does not
  retain those legacy effect bodies in their selected role. Node retains
  authenticated session/Work handling and the existing opaque browser and
  platform operations.
* The [measured job lines](receipts/cba162d255b2d12e58dca7310fde2078d6e942d85bd67bbddb607ceb9aa43770.json)
  retain the emitted crate name. All 64 milestones resolve it to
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
| MCP bindings | Canonical Rust owns 81 verified bindings in the normal Linux DEB. Node still brokers authentication, Work settlement and HTTP transport. | Verify each following whole action and remove its previous owner before recording a milestone. |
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

### Separate Linux x64 npm checks

At `b5a3a3e`, [installed-default run 261](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49878896199/job/153708840178)
verified all 70 bindings over ordinary stdio and authenticated HTTP. The
[exact npm receipt](receipts/bbbcbdc1dabb883e3b065db43bdf3f03d14f1013453948b7c04f644bec29d4ce.json)
records 204 stdio and 178 authenticated HTTP `tools/call` dispatches, plus one
`resources/read` per transport. Navigate and Handoff each dispatched once per
transport and failed closed without their Rust owner, independently of
[Debian proof](receipts/ecbe02bce706ba4c6ba0f25aa91d19a181a625641d4c9edb15330bcac7b94156.json).


At `6ca1104`, [installed-default run 260](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49871947319/job/153684217001)
verified all 68 bindings over ordinary stdio and authenticated HTTP. The
[exact npm receipt](receipts/d8fa538b7d7408549ca529284d97f03d8c52e5b4b9460f716440d4bf2bc44a3a.json)
records 202 stdio and 176 authenticated HTTP `tools/call` dispatches, plus one
`resources/read` per transport. Two Close Tab dispatches per transport,
wrong-workspace refusal and same-app owner loss passed independently of the
[Debian proof](receipts/a9b2d673ff58af8872286891b3fe4bd3afae4b41b3b3e5d2531676831b317fd7.json).


At `bf8d0f5`, [installed-default run 259](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49863142124/job/153653054628)
verified all 67 bindings over ordinary stdio and authenticated HTTP. The
[exact npm receipt](receipts/890aa81ed755cf78fd9a1c13a2737b7668b0989b9fa913c5aac00658223e21a2.json)
records 200 stdio and 174 authenticated HTTP `tools/call` dispatches, plus one
`resources/read` per transport. Both transports verified UI Network and the
withheld-owner denial, independently of the
[Debian proof](receipts/fa478dd326bdb5a14a3da1610fe30e50acd93b19707111a748a47c0fbd6ea8e6.json).


At `614b91e`, [installed-default run 258](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49854493506/job/153622424771)
verified all 66 bindings over ordinary stdio and authenticated HTTP. The
[exact artifact receipt](receipts/23f0c9248753c6f6cc288d3814cbd291e417c89954fd4157ac3edb216268eb27.json)
pins the ZIP, tarball, executable and acceptance JSON. It contains 198 stdio
and 172 authenticated HTTP `tools/call` dispatches, plus one `resources/read`
per transport. Both transports verified Git Push and Computer Displays,
including the withheld-owner denials. This is independent of the
[Debian proof](receipts/e32d3b51c60ad3e01a76e56f9d7a34ba50c5d1d104f6fd6e72e593f8692c313f.json).


At `d6c7bbd`, [installed-default run 254](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49819402053/job/153497353423)
verified all 64 bindings through both ordinary npm transports. The
[separate npm receipt](receipts/0d1b07229c2b9aa56d3248ce621bea08f77875230b05109a05753fcaf3cd93a9.json)
pins GitHub artifact 17012810778 and the measured ZIP, tarball,
executable and acceptance JSON. It records 192 stdio and 166 authenticated
HTTP `tools/call` dispatches and one `resources/read` per transport. All
360 correlations were distinct UUIDv4s. The private headed fixture used
a real two-tab session on each transport. It verified the ordered inventory,
wrong-workspace and withheld-owner denial, and closure of the same session.
The npm artifact does not substitute for the Debian evidence.

At the previous `9d1ad736`, [installed-default run 252](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49804705153/job/153445634756)
verified all 63 bindings through both ordinary npm transports. The
[separate npm receipt](receipts/3a373a761d6b737ff35f1af7591a4bf1c24e14df86724c084cfa75d513fd36a7.json)
binds GitHub artifact 17003384489 and its measured ZIP, tarball,
executable and acceptance JSON. It records 191 stdio and 165 authenticated
HTTP `tools/call` dispatches, plus one `resources/read` per transport.
All 358 correlations were distinct UUIDv4s. Both transports verified two
Console calls against the same owned session: the bounded tail, the clear
and the zero-entry readback. Both denied a wrong scope and a withheld
canonical owner. Only stdio retained the empty array. HTTP used Work after
restart. The npm ELF and tarball are separate from the Debian evidence.

At the previous `f0cad156`, [installed-default run 250](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49788060248/job/153388205031)
verified all 62 bindings through both ordinary npm transports. The
[separate npm receipt](receipts/7f9a72c897d750da66b09653835352e87ceb3452369f95cfacf06cd780ffce09.json) binds GitHub artifact
16995902855 and its measured ZIP, tarball, executable and acceptance JSON.
It records 189 stdio and 163 authenticated HTTP `tools/call` dispatches,
plus one `resources/read` per transport. All 354 correlations were distinct
UUIDv4s. Each transport used two owned starts and one same-session click,
denied the missing canonical owner, and confirmed the page disclosure.
The HTTP check used Work after restart. The npm executable and tarball
do not substitute for the independent Debian measurements.

At the previous `65fd953e`, [installed-default run 239](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49546480280/job/152548993612)
verified all 60 bindings through both ordinary npm transports. The
[separate npm receipt](receipts/f58a7d71a1d44d2a7754e100c535d25051eba51a0f3e5803861297bdd5be9235.json)
covers 186 stdio and 160 authenticated HTTP `tools/call` dispatches,
plus one `resources/read` per transport. All 348 correlations were distinct
UUIDv4s. Both transports confirmed Navigate’s redirect and query redaction,
denied a different workspace and refused a missing canonical executable.
The HTTP check used Work after restart. GitHub artifact 16884020374 and
its npm executable are independent of the measured Debian build.

At the previous `cc4b0da`, [installed-default run 238](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49541737034/job/152532440266)
verified the same 59 bindings through both ordinary npm transports.
There were 185 stdio and 159 authenticated HTTP `tools/call` dispatches,
plus one `resources/read` per transport. All 346 correlations were distinct UUIDv4s.
The [independent npm receipt](receipts/9ced9e47a57df93da61b40de8a4000a0ef0620a882718c41516a75197d095409.json)
pins GitHub artifact 16882005754, the npm archive, its canonical ELF and
acceptance JSON. Every dispatch used Rust without legacy fallback. The
measured npm ELF is distinct from the hosted DEB ELF; the packages were
not substituted for one another.

At `0b164036`, [installed-default run 236](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49537198012/job/152516513335)
verified the same 57 bindings through both ordinary npm transports. There were
184 stdio and 157 authenticated HTTP `tools/call` dispatches, plus one
`resources/read` per transport. All 343 correlations were distinct UUIDv4s.
The verified Rust executable handled every dispatch without legacy fallback.
The [independent npm receipt](receipts/a09175715d5419bf113a69a2cbde5ffd0f3e7d54566ec24922793e63c32eeb71.json)
pins GitHub artifact 16878484123 and its measured ZIP, tarball, executable and
acceptance JSON hashes. Its ELF `c28fbd6b560e2d6ca5b3fc9fa590b3475ff00ea1e3a6c2989babab76dd3c4f27`
is different from the DEB ELF. Neither it nor the npm tarball was used to
stand in for the measured Debian release input.

At `ed0a044d`, [installed-default run 218](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49472680109/job/152296685476)
verified all 50 bindings on both transports. The normal archive produced
172 stdio and 149 authenticated HTTP `tools/call` dispatches, plus one
`resources/read` per transport. All 323 correlations were distinct.
Every dispatch used the canonical Rust service without legacy fallback.
Each transport verified a dry-run, one scoped local commit, preservation
of unrelated staged bytes and refusal without the Rust owner. Stdio also
refused a foreign principal. The 20,426 regular files contained neither
the original Node Commit body nor its runtime-import variant.

- GitHub artifact `16849050470`, ZIP SHA-256: `c4ee64852e95b256796fd68b29de2d1e176b25541ff91feedb9310bca7dd906d`
- npm tarball SHA-256: `9f3898404fa2c357e5a608b91c7cce1c88ff9a5df3869919e9baa15af0d6c6d5`
- npm `relai-mcp` SHA-256: `ab2c7d2336ec5ad69aed67448f0fa7ff56d65f74a1ff83f84e91b14961d9c97a`
- `acceptance.json` SHA-256: `e8f94181e200635ffdb8e9d4280ec40f95db2dd3f0bd715e89d3b5c5e61c76f5`

At the previous `007ef7ac`, [installed-default run 217](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49471537971/job/152292862767)
verified all 49 bindings on both transports. The normal archive produced
170 stdio and 147 authenticated HTTP `tools/call` dispatches, plus one
`resources/read` per transport. All 319 correlations were distinct.
Every dispatch used the canonical Rust service without legacy fallback.
Each transport verified three Process Start decisions, including reuse,
and a Compose coordinator alongside a nested Read. Both actions refused
a missing owner. Across 20,424 regular files, neither legacy owner body
was present.

- GitHub artifact `16846169846`, ZIP SHA-256: `784e5ce0791262bc553501d118695bdec4a93edcaf0311ea431e8e95adcc1f4d`
- npm tarball SHA-256: `a82864bda34a8356ea187f0aab21f1c0e92abbb00ddd82040e0c2d41f633df2b`
- npm `relai-mcp` SHA-256: `64d30b18cf2d3791721f5824d7d82932a33698a5cb131119638c02ff5abc3858`
- `acceptance.json` SHA-256: `dbee812ebc3cf692466757a93097413f54487fd672ed1bfd0c49f2ed17be8788`

At the previous `4d35d0a1`, [installed-default run 213](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49468413025/job/152282430808)
verified all 47 bindings on both transports. The regular Linux x64 archive
produced 166 stdio and 143 authenticated HTTP `tools/call` dispatches, plus
one `resources/read` on each transport. All 311 correlations were distinct.
Every dispatch used the canonical Rust service without legacy fallback.
Tidy Run and Restore each produced two dispatches per transport and both
refused a missing owner. A foreign stdio principal was refused as well.
Across 20,421 regular files, neither superseded Node body was present.

- GitHub artifact `16846088491`, ZIP SHA-256: `ff17b047d63c24de3db575d2d341de9adcbb77885f7667270e4f2b728fa47f25`
- npm tarball SHA-256: `3cfdb6db852b403346fa9e3bda4ff8de0864c432b2b97601fe75c0eee8f8dbff`
- npm `relai-mcp` SHA-256: `9ee003d696282d5ce05f746457d1bca284c8f79340978d5891d4013eca27b3bf`
- `acceptance.json` SHA-256: `99a6956f8fc045e7902c33794891ef8cedebcd02a364cdd79fc280e2d385653b`

At the previous `5337f465`, [installed-default run 211](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49467171584/job/152278355133)
verified the same 45 bindings on both transports. The normal Linux x64
archive produced 161 stdio and 138 authenticated HTTP `tools/call` dispatches,
plus one `resources/read` per transport. All 301 correlations were distinct.
Every dispatch used the canonical Rust service without legacy fallback.
The seven added bindings refused a missing owner on both transports.
The archive had 20,419 regular files. The seven new bindings used
only their selected adapters or declarations, without their former Node owners.

- GitHub artifact `16846191567`, ZIP SHA-256: `f7f5677c5db569385923c109a977ac4ad614dc6870c69a87686ef55c5db30c91`
- npm tarball SHA-256: `84c0b6499c030b668e6fb15b5b6244ed674434bc6b68dc10550fce11e68b7d10`
- npm `relai-mcp` SHA-256: `02fc03ea8d7fe50bbd592af15aaf1ad852bcfa3ccba58a099a61a215562a7756`
- `acceptance.json` SHA-256: `f90b33a1c8edc6b3c96d5f91e1513630e7cd224054445632a4122b1275047838`

At the previous `a60554d9`, [installed-default run 199](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49235968126/job/151470756364)
verified the same 38 bindings in the separate Linux x64 npm archive.
The acceptance receipt contains 129 stdio and 111 authenticated HTTP
`tools/call` dispatches, plus one `resources/read` on each transport.
All 242 correlations were distinct. Each dispatch used Rust without
legacy fallback. Impact and Related each emitted two dispatches on each
transport. Both denied a missing owner. The HTTP calls ran after restart.
The 20,408 regular archive members included only the selected re-exports
at both public registrations, not their original Node projections.

- GitHub artifact `16727941406`, ZIP SHA-256: `3cec8534ba411b70efb058040a6ecf309bb84e5ba9e1427aecdb1116e8b3c047`
- npm tarball SHA-256: `69b031e7d4b25c14e457272ae787b7150e25c28ae02a1ab049cf1025a61900d9`
- npm `relai-mcp` SHA-256: `2b0d9400c26fffef460f9cf31e25adf63f74b1fbebebc7845e614c1afa64e8e8`
- `acceptance.json` SHA-256: `340c0c35ea1e07b45ac09fa48b1cb6d517406bf6cdcc39a68427dd42a3cdba5c`

At the previous `be92f8f9` source, [installed-default run 196](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49234573645/job/151466247686)
verified the 17 added actions over stdio and authenticated HTTP. Each transport
returned 40 Rust dispatches for those actions, without fallback. Four supporting
calls checked Process Read and Goal Status. All 84 correlations were distinct.
The tests withheld the executable on both transports. This archive is separate
from the DEB and contributes no additional ledger entries.

- GitHub artifact `16727501521`, ZIP SHA-256: `c747c523c538591ee86735c88955fb5e5ba67ce1ba8c5645713797c55886e174`
- npm tarball SHA-256: `21e4fc09de14f34209211008038bbbdafe34fd4213766a344bc66f8281c07351`
- npm `relai-mcp` SHA-256: `bbf2592d73d9d1dc16530a0b8187b33a32c9358d2098117173a5035a1de1d6e6`
- `acceptance.json` SHA-256: `a075cbb51859b909d683a9539f165104d81663046859643a460a3e5ebb199d95`

The tarball contained 20,404 distinct regular files. The nine superseded files
were absent, the eight replacement modules matched their selected exports,
and no file matched the original owner bodies byte for byte.

The following earlier installed-default jobs also passed on Linux x64. Each job
used its own npm archive. None supplies a Debian receipt or advances the
score for any additional binding.

| Binding | Commit | Hosted check |
| --- | --- | --- |
| Process Read | `de2786d555d2a6347414fcf02701c30b7a98e6cf` | [Run 137](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/48942862489/job/150531742149) |
| Goal Status | `f31f66e34f347ea1a6626c979462b3541705e099` | [Run 138](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/48943275585/job/150533060456) |
| Validation Diagnostics | `c79e59b03f93ad20b7cd671c5b2cf574cfbcce13` | [Run 139](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/48943702017/job/150534433958) |
| Work Result | `e69518c3ce7c444fbad50cc25a2350c77ead9846` | [Run 147](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49066114428/job/150928710698) |
| Changes Checkpoint | `e56a0c0c539f902b8f53fa9b7a0335a684501f5c` | [Run 151](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49066901173/job/150931252486) |
| Validation Checks | `571dbfbe0b85b7827ca038e171ed99ef7fef53d2` | [Run 154](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49068737126/job/150937086947) |
| Changes Diff | `88a8426130da18768ae251ad6854b08b63fe0adb` | [Run 161](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49071042090/job/150944428045) |
| Work Status | `fa39fcd56e4ce4e8fe80fb0f888aa639d61e6706` | [Run 165](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49073253748/job/150951415953) |
| HTTP validation and Tidy Plan | `2d535bc16f33ea720f95dc1c150d15163c993f7c` | [Run 171](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49080140143/job/150973056522) |
| Work Plan | `da2e3fd3569aebc11c6f80dd210cb2424bcac038` | [Run 173](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49085506682/job/150989910505) |
| Inspect Diagnostics | `3186035cc6036142bf3547da5e2acc816e16e473` | [Run 174](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/49088065078/job/150998059908) |

The Inspect Diagnostics npm check verified one Rust dispatch over stdio
and one over authenticated HTTP using a bound Work after restart. Both
returned ordered readiness without running the commands and refused to
fall back when Rust was unavailable. The public module in the archive
contains only the installed adapter export.
The npm archive SHA-256 was
`adab578cc115603b0b10be148c310b749207780baaffd3e36a3836190f7a78ee`;
its `relai-mcp` SHA-256 was
`a44eb7b3ba24f6756f62042e5797a510fa261553c8d38adda24201d7b441f888`.

The Work Plan npm check verified a durable replacement and an unchanged
retry on both stdio and authenticated HTTP. Both denied a foreign Work
and refused to write with the Rust owner withheld. The plan stayed intact.
All four Plan calls and ten companion Work Status and Work Result calls
had distinct Rust dispatches without fallback.
The npm archive SHA-256 was
`c4acdeec0603003b000e0d84d60365ee101a5bbd1816a3cb05b87a731896d67d`;
its `relai-mcp` SHA-256 was
`3dae2b112c7af34ac17dc190ba10ce60f1de66d7b26669f334894dbf04993222`.

The separate npm test verified six stdio and seven authenticated HTTP
dispatches for HTTP validation. It checked redirects, credential exclusion,
streamed summaries, restart and refusal without the Rust owner. Tidy Plan
added two calls per transport. Both checked session-only candidates, a
15-minute private plan, one journal entry per plan and missing-owner refusal.
All 17 dispatches had distinct correlations and no legacy fallback.
The npm archive SHA-256 was
`bd966bf44eb8ae9cc47c4acc74b1e0c5747df038e4b224d468bc39e538ee3d2f`;
its `relai-mcp` SHA-256 was
`f6196303215f9d1b6aec53f575788efdde78450faf3cf35bcd9e2f04a9a0afee`.

The separate Work Status npm test verified three stdio and three
authenticated HTTP calls using each transport’s own producer. Both transports verified
receipt-only and detailed results, cursor use and taskless full status.
Both denied a foreign caller and a missing Rust owner. Four additional
HTTP dispatches checked the first workspace binding and state after restart.
The npm archive SHA-256 was
`d210bc8bc96e80574941887659e95687ddde1911047b3ae676dad9280d43971d`;
its `relai-mcp` SHA-256 was
`675899c76964240753435be7f789f9932f70fac7a5887cf6b14c60d4fbb344a0`.

The separate Changes Diff npm test verified four stdio and four authenticated
HTTP calls over the same review cases, plus two untracked-file stdio calls.
Both transports refused explicit and implicit Diff without the Rust owner.
The npm archive SHA-256 was
`5c61639ef1c83cc7ae9f97b6ef18051757de4332e100203026349edac4b31aa6`;
its `relai-mcp` SHA-256 was
`426629588bc0f356cfd15df4258473b0c7136677f8b9a2cbf5b1c1f464031b57`.

The separate Validation Checks npm test verified three stdio and two
authenticated HTTP calls without fallback. It exercised post-edit validation,
closed the Work without rerunning checks and verified a Work-scoped call
after restart. Both transports refused a missing Rust owner.
The npm archive SHA-256 was
`ec40dfbf500cac65ede3e735c7818368f4e87913d22cc30c96cb96ad76ccda9a`;
its `relai-mcp` SHA-256 was
`e1a4d1ae714b360e5019663e90467dff38c3be0e89b52f71535dd6969cdbf7bb`.

The separate Changes Checkpoint npm test verified two stdio and two
authenticated HTTP calls without fallback. Both transports enforced task
scope, replayed the original saved bytes and refused a missing Rust owner.
The npm archive SHA-256 was
`2bb05acf336c54a2c28ec58129ce044d1205ef9f2e749e6e46f7669d57b3bd43`;
its `relai-mcp` SHA-256 was
`b162254c5ee0b48dbc85f58e855d58088cabe326d4bf853b90e41ed9a3c277f6`.

The separate Work Result npm test verified two stdio and two authenticated
HTTP calls without fallback. On each transport, it checked a pending wait,
cancellation, cleanup of the same producer and denial for a foreign caller
or a missing owner. The npm archive SHA-256 was
`b66b0e864ff854a8c9e391f6ecda3f0e0e2af27e427e236ea22504d83fb2042a`;
its `relai-mcp` SHA-256 was
`1932362e8a637fefa1a787b2a7e9b8ef498feeb28710af94a2a544918b3832be`.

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
