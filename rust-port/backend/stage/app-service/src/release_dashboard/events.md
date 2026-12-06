# Released Dashboard live updates

The normal local HTTP service supports the released Dashboard's
`GET /events` when it has loaded the owner-selected normal configuration.
It uses the same authenticated Dashboard session cookie as Overview, never
a bootstrap parameter or the MCP bearer. It does not source new directories
from the request or do project discovery.

The release client subscribes to one EventSource with a `ready` frame, then
compares its stream ID and domain revisions to `GET /api/dashboard/v10`'s
`live` metadata. This live ID is separate from the aggregate `snapshot` ID.
The Rust service uses the same live ID/revisions across the two routes. The
ready frame has no ID, and workspace event IDs are `streamId:sequence`.
The same observation drives both Overview and workspace changes. Unchanged
state does not advance a revision. The connection sends the release's
`: keepalive <epoch milliseconds>` comment every 15 seconds. It ignores
`Last-Event-ID`, as the release does: reconnect sends a fresh ready frame
and the original frontend catches up using V10.

The implemented live producer is the metadata-only workspace availability
probe: directory availability and the presence or absence of its Git
metadata, not a working-tree, branch or remote refresh. The event patches
operational state for the configured alias without overriding its cold
task summary. A changed sealed History input produces the released generic
`dashboard.error` shape and advances the task catch-up revision, not a
fabricated task event. History refusal is authoritative and the immutable
capture is never repaired or rewritten. Task activity, connection activity,
process and diagnostics producers are not emulated or advertised.

The service has at most eight open Dashboard streams and a shared broadcast
backlog of 16 frames, each below 64 KiB. A lagging receiver disconnects and
uses normal catch-up rather than silently skipping revisions. A response
owns its slot until disconnect; no worker runs per client. The sole shared
sampler checks at most once per second while a stream is subscribed and never
reads SQLite contents. Each open stream has the Dashboard's 12-hour session
horizon. In managed mode closing the private parent pipe stops the sampler,
closes open response bodies and lets the HTTP service shut down normally.

## Reproduce

After a normal offline service build, from `rust-port`:
```sh
node replay-release-events.mjs
node replay-release-overview.mjs
```

The first command checks actual loopback HTTP for both the pinned 1.3.0
release and the normal Rust binary. An ordinary synthetic Git workspace
loses its Git metadata while both clients are connected. The parsed delta
state is identical and the existing release store applies the Rust frame
without losing the retained History task. It also verifies both heartbeat
frames, idle/reconnect catch-up, the connection cap and release of retired
slots, the cookie boundary, a refused fixture sidecar without DB/config
changes, and clean managed service exit with an idle stream still open.
Only disposable test configuration, a workspace and a closed copy are
involved. No account, live profile, external network, deploy or migration
is used.
