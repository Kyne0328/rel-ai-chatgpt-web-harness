# Native selected-session fixture seeder

The status-only native History preview can opt into two pinned binaries:
`relai-history-session-fixture` to make one disposable sample and
`relai-history-session-preview` to classify a fixed selected result. The
seeder is not a path picker, backup restore, history importer, startup job,
or interface to a supplied database.

Run only `relai-history-session-fixture seed`. The launcher selects a new,
empty, launcher-owned mode-0700 directory directly under canonical `/tmp`,
with a name starting `relai-native-history-session-` followed by a short
alphanumeric/hyphen suffix. Nothing from stdin or the environment can
select a database, workspace, owner, event, or filename. The helper
validates the actual working directory and does not open any preexisting
member or replace a target. It creates one private exclusive stage,
constructs pinned release 2/6 SQLite in rollback-journal format, checks the
result through the selected-session reader, and atomically publishes only
a mode-0600, at-most-512-KiB `source.sqlite`.

The canonical receipt is `{"fixtureOnly":true,"seeded":true,"standalone":true}`
followed by LF. The file is discardable. A trusted caller waits for positive
reap, pins the separate reader, independently stamps the file, reads with
fixed scope, checks no file changes, and removes its temporary directory.
A forced kill can leave only disposable staging; the launcher owns cleanup
after the child has actually exited. A post-publication filesystem error
can leave one complete validated file without a success receipt; do not use
it as a result. Scope errors or failed demands expose no data.

The fixed workspace is `sample`; the fixture fingerprint of
`local:trusted` is
`nsMYmGf1WwYQbcRZGYjCx9jITdsyjJwb4UqCGbWiZ5w`. This is an internal
fixture filter, not a token. The selected work IDs:

- `selected` has three retained events. The current session payload
  contains only the newest; two earlier untimed events survive in the
  released-style ledger. A page of one row has a continuation.
- `empty` exists and has zero retained events.
- `unavailable` exists for another synthetic principal and is
  indistinguishable from a nonexistent selection to the chosen principal.

The app-facing result is status and retained count only. Seeder/reader
transport is private to the explicit preview; do not display the input
identifiers, event content, raw replies, principal, file path, or cursor.

## Replay (disposable fixture only)

With the pinned cached toolchains, from `rust-port`:

```sh
cargo build --offline --locked --bin relai-history-session-fixture --bin relai-history-session-preview
node replay-history-session-fixture.mjs
node replay-history-session.mjs
```

The first replay proves the fixed seeder yields all three native decisions,
preserves the release-style retained ledger, refuses scope and output
conflicts, and never changes a sealed fixture reader input. The second
replay compares the reader's existence, count, paging and scoped DTO with
the actual pinned 1.3.0 viewer and public history contract on separate
synthetic data. No real profile or installed history is accessed.
