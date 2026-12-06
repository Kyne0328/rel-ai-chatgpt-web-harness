# Read-only selected History session

The released 1.3.0 History viewer distinguishes a selected session with
zero recorded events from a missing session. The workspace history list
alone cannot make that distinction or show the selected session's retained
event count. This preview adds those two facts without opening the full
dashboard detail path, invoking its activity reconciliation, or attaching
raw audit records.

`relai-history-session-preview PRIVATE_FIXTURE_DIR` reads only
`source.sqlite` from an explicitly prepared owner-controlled closed fixture.
It requires a recognized final catalog and compatibility/extension markers
2/6; the existing preflight rejects unsafe inputs and sidecars. It does not
accept a live profile, choose a backup, follow alternate paths, import data,
or restore anything. The supplied directory must be exclusively owned for
the duration of the read.

The caller sends one UTF-8 JSON line (at most 4096 bytes including LF) and
closes stdin. Required fields are an ASCII fixture workspace alias, current
principal's canonical 32-byte base64url fingerprint, and the selected
`taskId`. The caller must establish this scope at an authorized boundary;
a fingerprint in the fixture protocol is a row filter, not authentication.
Optional `limit` defaults to 20 (range 1–100); `maxResponseBytes` defaults
to 4096 (range 2048–8192 including LF). Continue for the **same** selection
with the previous page's opaque `nextCursor`.

Example input shape (shown using a fictional fingerprint):

```json
{"workspace":"sample","principalFingerprint":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","taskId":"selected","limit":10}
```

For an available selection, the single JSON reply has `contractVersion:1`,
`fixtureOnly:true`, `readOnly:true`, `found:true` and
`activity:{entries,page:{hasMore,nextCursor,totalCount}}`. Entries are the
already bounded/redacted public work-activity fields. The cursor is scoped
like the released work-history tool; it is not the dashboard's raw cursor
object or a credential. As with the public DTO, compaction can include
`truncated`, `originalBytes` and `nextAction` in `activity`. A count is the
number of retained ledger rows for this selection, not the number visible
on one page or currently embedded in its session payload. A real empty
session has `found:true`, entries `[]`, total count `0`, and no continuation.

Missing, unreadable, wrong-owner, wrong-workspace, or conflicting canonical
and summary scope all use the same `found:false, reason:"session_unavailable"`
reply, with no task, cursor, owner, or count. Existence, count and page use one
SQLite read transaction on the same closed snapshot. Structural failures and
malformed requests instead exit nonzero with a fixed error code and no result.
No unscoped counts, title, trace, live status, reconciliation, analytics, or
auxiliary histories are emitted.

## Replay against the released viewer

From `rust-port`, with the cached pinned Rust/Node toolchains and the sibling
1.3.0 comparator at `d3fe775b8f61d858c6e205fba970bc4a21f43376`:

```sh
cargo build --offline --locked --bin relai-history-session-preview
node replay-history-session.mjs
```

This invokes the actual release's activity-only dashboard session projection
on a separately generated disposable profile, and compares existence,
retained count and page order. The sanitized entry subset and opaque
cursors are compared to the release's scoped public history reader. It checks
untimed continuation, a three-event retained ledger after the latest session
payload shrank to one event, owner isolation, and a bounded response.
The Rust input's bytes and members must remain unchanged.
