# Prepare the bundled legacy v3 history sample

This is an explicit fixture producer, not a general import, restore, backup,
or installed-profile migration. It has one compiled-in synthetic v3 session
and reads no externally supplied JSON or file path. It creates a standalone
snapshot usable by the existing closed history readers.

The input has two identical-looking observations with no IDs and one
observation with an existing operation ID. The 1.3.0 importer assigns
distinct deterministic IDs to the first two using sanitized content and
occurrence position. The already recorded identity is kept. The fixed
sample also exercises completed-task progress, saved summary fallback,
and the source timestamp used for row ordering.

Run exactly `relai-history-sample-prepare prepare` from a newly minted,
mode-0700 `/tmp/relai-native-history-prepare-*` directory. No input comes
from stdin, a profile, or a file chosen by the caller. The working database
is a new private 2/5 SQLite predecessor, upgraded by the existing verified
2/5→2/6 copy-only upgrader. After reopening the draft via the actual scoped
Rust readers, the producer publishes exactly one closed mode-0600
`source.sqlite`. Existing content, including links or a competing output,
is never removed or replaced. The private stage is removed using its
owned handle. If publication succeeds but directory sync cannot be
confirmed, the already linked complete fixture is not silently deleted.

The bounded receipt reports verified sample row counts and occurrence
preservation, without IDs, paths, keys, or contents. No release import
completion marker, legacy archive or recovery file is synthesized. The
SQLite compatibility version and extension number are not the legacy JSON
session version.

## Offline comparison

```sh
cargo build --offline --locked --bin relai-history-sample-prepare \
  --bin relai-history-preflight --bin relai-history-events-preview
node replay-history-sample-prepare.mjs
```

The test runs the pinned 1.3.0 legacy import on the same bundled benign
sample bytes in a separate temporary comparator. It compares normalized
stored rows, retained event identity and counters, and task/activity
pages (including each occurrence across a page boundary). It also checks
that independent preparation preserves occurrence identity, scoped
readers leave the output unchanged, existing claims remain untouched and
concurrent publication produces only one complete fixture. None of these
checks implies support for arbitrary legacy inputs or production cutover.
