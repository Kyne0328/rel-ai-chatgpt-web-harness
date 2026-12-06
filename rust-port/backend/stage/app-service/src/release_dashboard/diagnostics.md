# Released Dashboard Troubleshooting

The normal Dashboard uses its existing cookie-authenticated
`GET /api/diagnostics[?workspace=<alias>]` and the released report and
renderer fields. A request can select an exact already-configured alias;
it cannot select any path, process, database, or log. Local availability
means only that the configured project path is a directory. A missing or
unavailable project produces the released project-unavailable and
mutation-blocked findings. The local transport receipt distinguishes a
Dashboard-only launch from the separately mounted local MCP handler.
No active public or remote connection is inferred.

The report keeps only safe labels, flags, the supported findings and their
counts. It does not repeat absolute project paths or runtime error text.
A full report checks up to 64 known aliases; on a larger list a selection is
required. Supported aliases use the ordinary Dashboard workspace naming
characters, with a length limit of 80. Unsupported legacy aliases count
only as an excluded aggregate, and malformed or unknown requests do not
echo the incoming value.

Service logs, failed activity, request history, resource measurements,
and Git/PTY checks are not collected. The report includes a visible
partial-evidence warning and marks checks `Not run` so empty arrays
cannot be taken as evidence that no failure occurred. The release's
unavailable runtime-log shape is intentional. The API does not read
`service.log`, audit files, config backups, dotenv, connection profiles,
history or raw errors; it never performs reset, recovery, restart, telemetry,
or external account/network operations.

## Replay

After a normal locked/offline service build, from `rust-port`:

```sh
node replay-release-diagnostics.mjs
```

The proof uses actual Rust HTTP and pinned release health-monitor, report
and renderer functions; it does not invoke the released diagnostics
route's Git/PTY/system-resource subprocess checks. It compares the exact
supported finding IDs, classifications, actions, renderer filters and
numeric summaries for present, absent and restored projects and for mounted
and unmounted local MCP. The replay calls out two deliberate wording
differences: the released scrubber over-redacts its fixed missing-credential
phrase, and its tunnel finding asks to reconnect an unimplemented service.
Neither difference changes the finding classification. It verifies the cookie gate, path/scope and limit
refusals, untouched disposable state including decoy logs, and managed
shutdown. Use `--oracle-only` for the pinned release fixture without a
Rust binary.
