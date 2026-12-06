# Released Overview read path

The normal service returns `GET /api/dashboard/v10` only for an authorized
Dashboard session with an explicitly loaded normal configuration. The web
request cannot choose a path. An optional validated, closed History source
provides the persisted task summaries. No profile is discovered or imported
by the Overview handler.

The current projection provides the released Overview's configured
workspace aliases, path availability, health findings, cold task summaries,
idle activity, connection layers and model-version-4 snapshot. Each service
instance uses a public stream identifier independent of authorization;
sequence increases, the UTC time is measured and the revision is a digest of
the rendered state rather than the time.

A Dashboard HTTP listener is not itself an MCP connection. No local MCP
tool is advertised without the separately mounted owner grant. The current
granted local connector exposes `relai_read` and `relai_snapshot`. The public
tunnel stays disabled, ChatGPT stays unavailable and no authentication or
request is said to have been observed. The [local event stream](events.md)
reports supported workspace changes and a closed-history availability
error; it does not report activity from unsupported runtime providers.
No remote readiness, project discovery, audit replay, active-task
reconciliation, or runtime compatibility is claimed by this handler.

With the pinned 1.3.0 sources and assets prepared, the following command
compares the actual released HTTP handler and the normal Rust service in
separate private fixture directories:

```sh
node replay-release-overview.mjs
```

The replay requires a previously built normal `relai-service`. It starts
loopback-only fixture services with explicit config/state inputs. It
checks owner authorization, real located/missing project aliases,
persisted History, deterministic renderer data, generated snapshot
invariants, honest availability with and without the local read grant,
and that the closed SQLite bytes are not changed.
