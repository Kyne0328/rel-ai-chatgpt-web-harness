# Released Dashboard History reads

The Dashboard history backend expects an explicit, complete, app-owned
closed state directory. It opens the released application's
`durable-state.sqlite` directly. It does not run legacy import, a schema
upgrade, or backup formatting. A cleanly closed released database may
still have a WAL header. This is not permission to take a main-only copy
from a live profile. A copy with sidecars, unknown catalog/schema,
unverified permissions or a changed file fails closed.

The router must require Dashboard owner authorization before calling
`DashboardHistory::get`. A regular MCP or project grant is not sufficient.
GET `/api/tasks/history` uses the release's workspace filter and
`{updatedAtMs,id}` cursor. GET `/api/tasks/session` uses `task`,
`activityOnly=1`, `activityLimit`, and the released event cursor object
`{eventTimestamp,taskUpdatedAtMs,taskId,eventIndex}`. Do not substitute
the MCP opaque cursor or its principal-scoped projection for these routes.

The current cold persisted reader covers completed, failed, cancelled,
and inactive sessions. It returns the release envelopes for the
verified closed-state cases; it does not perform live inactivity
reconciliation, merge an active runtime's pending records, replay audit
state, or project linked Goal Mode. A selected record needing
unsupported Goal Mode or diagnostic trace state reports unavailable
rather than fabricating that data. Event and history response contracts
here are not evidence for those unported runtime branches.

Run the actual release-owned differential from `rust-port` with the
pinned toolchain:

```sh
cargo build --offline --locked --bin relai-dashboard-history-replay
node replay-dashboard-history.mjs
cargo build --offline --locked --bin relai-service
RELAI_HISTORY_REPLAY_HTTP=1 node replay-dashboard-history.mjs
```

The local replay bridge is only a fixture comparator, not an additional
service. It uses actual pinned released writes and Dashboard handlers on
an isolated private directory. Rust receives the unchanged ordinary
closed database bytes, not a converted fixture or a copy of a live
installed profile.

The optional HTTP leg starts the ordinary `relai-service` with the explicit
closed state directory and the pinned release's Dashboard assets. It
compares those same responses across the authenticated Dashboard cookie
boundary and proves that anonymous requests and bootstrap codes used
directly against the APIs do not grant access.
