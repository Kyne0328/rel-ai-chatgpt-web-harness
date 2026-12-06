# Selected historical validation badge

The released 1.3.0 Sessions Details view and task brief show a **recorded**
validation label. The persisted result can be “Out of date; recheck,” not
simply “Failed” because the task has the coarse `validation_failed` state.
A finished task with an older running validation event likewise does not
have a check running now. This preview returns that historical scalar
badge, not validation authority, freshness, or a command recommendation.

Invoke `relai-history-validation-preview PRIVATE_FIXTURE_DIR` only with an
explicit, owned, sealed rollback-journal `source.sqlite` from an approved
disposable fixture. It uses the known final-catalog preflight and existing
read-only history connection; it never opens installed live profiles.
Send one compact UTF-8 JSON object and LF, then close stdin. The frame limit
is 1024 bytes including LF. The only required keys are `workspace`,
`principalFingerprint`, and `taskId`. Workspace and task are bounded fixture
identifiers; the caller supplies the authorized scope. The fingerprint is
a 32-byte canonical base64url filter, not an authentication secret.

A recognized nonactive selected task yields the versioned, small receipt:

```json
{"contractVersion":1,"fixtureOnly":true,"readOnly":true,"found":true,"freshnessVerified":false,"recordedValidation":{"status":"stale","label":"Out of date; recheck","tone":"warn"}}
```

The label and tone follow the released display precedence. The first
recorded nonempty field among `validation`, `validationPlan.status`, and
`validationStatus` is used. “Out of date; recheck,” “Cancelled” and
“Not required” override the coarse `validation_failed` state. “Passed”
means only that this old snapshot recorded a pass. No check receipts or
repository evidence were evaluated and no steps are suggested or run.

A bounded single selection reads only scalar fields under one SQLite read
transaction, and requires canonical and summary scope to agree. It never
reads the task's retained event table, audit, or auxiliary search data
for this projection. No title, task ID, scope, age, path, timestamp,
fingerprint, command, output, or raw fields are emitted. Unsupported or
active state, malformed validation claims, inaccessible/foreign scope,
and nonexistent work have the identical `found:false`,
`reason:"session_unavailable"` reply. An already recorded “Unavailable”
badge for an eligible owned task is a different, valid found result.
Invalid framing, unsafe files, or structural failures instead exit
nonzero with a fixed code and no result.

## Differential replay

Use the cached pinned Rust/Node toolchains and the prepared sibling
Rel.AI 1.3.0 release at `d3fe775b8f61d858c6e205fba970bc4a21f43376`.
From `rust-port`:

```sh
cargo build --offline --locked --bin relai-history-validation-preview
node replay-history-validation.mjs
```

The replay uses the pinned release writer, persisted task reader with
reconciliation disabled, and actual Sessions badge function on synthetic
records; only the release comparator creates its private maintenance
backup. The Rust reader receives a separate sealed copy. The comparison
covers stale and coarse states, status precedence/fallback, an old running
event on a completed task, genuine “Not recorded,” and recorded
“Unavailable.” It also checks safe refusal of future/malformed claims,
canonical/summary disagreement, owner and workspace fences, sidecars,
and unchanged input bytes. No live database, checks, recovery, network,
desktop changes, or profile mutation are involved.
