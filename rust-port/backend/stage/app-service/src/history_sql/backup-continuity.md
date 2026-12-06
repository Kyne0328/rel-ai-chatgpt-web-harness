# Released backup → read-only History Check → scoped activity

A plain copy of the released `durable-state.sqlite` is not a safe History
Check input. Rel.AI 1.3.0 leaves the main file marked as WAL-mode even after
normal shutdown. An older main file copied without its WAL can have the
same header, no sidecars, and pass SQLite's integrity check while silently
missing committed activity. Rust rejects both rather than claiming an
apparently clean copy is complete. Do not remove sidecars or alter the
SQLite header to pass the check.

The verified handoff for this preview is a **standalone backup from a
controlled maintenance capture**, copied only after the backup operation
succeeds. The release's `maintainStateDatabase` checkpoints, checks integrity
and generates a standalone SQLite backup. Use the caller's known capture
receipt, not an arbitrary `.bak` file found on disk: a valid backup can still
be older than expected. History Check validates the supplied copy's format,
catalog and metadata, not capture provenance, freshness, or access rights.

The Rust preview opens the explicitly prepared, private, closed copy as
`source.sqlite` and uses the same bytes for preflight and read-only scoped
task/activity. A higher-level viewer must get workspace and principal scope
from a trusted boundary. Nothing discovers live application paths, creates
or rotates backups, touches WAL, restores records, or sends data. The native
synthetic-only History Check helper is unchanged and does not take any file
path. The old offline CLIs below are fixture QA entry points, not native
profile import.

## Reproduce (disposable fixtures only)

Use pinned release `1.3.0` at
`d3fe775b8f61d858c6e205fba970bc4a21f43376`, the prepared sibling
`baseline-run`, and the cached Rust/Node toolchains. From `rust-port`:

```sh
cargo build --offline --locked --bin relai-history-preflight --bin relai-history-events-preview
node replay-history-backup-continuity.mjs
```

The replay calls the actual release maintenance only against its freshly
generated synthetic state. It captures a stale main file after additional WAL
commits and a current main file after all connections close. Both raw copies
have no sidecars and pass integrity on independent comparison copies, yet
only one contains the latest committed rows. It proves both raw copies are
refused and the exact official captured backup passes. The same sealed
backup then reproduces the released scoped task/activity pagination,
including the latest event, an empty scope, and rejection of a cross-owner
cursor. The original backup and all Rust inputs retain identical bytes and
the reader creates no sidecars.
