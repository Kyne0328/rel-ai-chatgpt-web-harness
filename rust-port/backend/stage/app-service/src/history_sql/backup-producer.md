# Standalone history backup producer, synthetic fixture only

This small Unix preview demonstrates the missing producer half of
[the release backup handoff](backup-continuity.md). Rel.AI 1.3.0's
maintenance capture checks integrity and uses SQLite `VACUUM INTO` to make a
standalone backup. This Rust fixture uses the same backup primitive on a new
database it creates and owns. The preview **cannot accept a supplied profile
or snapshot** and is never a restore, migration, or backup destination for
existing user data.

## Contract

The only invocation is `relai-history-backup-fixture capture` with no path
arguments or stdin data. The trusted fixture launcher sets its working
directory to a newly created, empty, private owner-only mode-0700 directory,
named `relai-native-history-backup-<suffix>` directly under canonical `/tmp`.
The helper verifies the actual directory and refuses a nonempty or
out-of-scope directory without opening any of its members. Pre-existing file
or directory links inside it are treated as existing members, never followed.
This is a private launcher-owned fixture, not a guard against another
program deliberately changing the directory under the same OS identity.

The helper exclusively creates one private staging subdirectory within that
root. With SQLite's bundled engine it builds the exact pinned 2/6 catalog,
writes one sample task, then checkpoints the owned SQLite database. It commits
a second sample task in WAL and confirms the main file did not change after
that commit. The standalone capture is made to a reserved new staged file.
The capture phase checks that active main and WAL bytes remain unchanged.
Afterward the existing history preflight and scoped task/activity readers
verify the draft includes both events, including the latest commit. Maximum
published snapshot size is 512 KiB.

After validation and file sync, publication is atomic and non-replacing in
the same directory filesystem. The only final member is private mode-0600
`source.sqlite`. Normal failures clean up the helper's staging and never
overwrite a claimant. A killed helper can leave staging inside the disposable
root; the launcher must reap it before removing that owned directory. If a
filesystem failure occurs after atomic publication, the validated file may
already be present despite a nonzero exit; do not reuse the fixture or assign
success from file existence alone.

Success returns one compact JSON frame and LF, with no path, principal,
raw records, or error details, of the form:

```json
{"backupPublished":true,"catalog":"extension6_fixture","contractVersion":1,"extensionSchemaVersion":6,"fixtureOnly":true,"historyCheck":"ready","latestCommitIncluded":true,"schemaVersion":2,"scopedActivityRows":2,"scopedTaskRows":2,"verifiedStandalone":true}
```

Nonzero exit has no receipt. A future fixture consumer should pin the built
helper's SHA-256, bound stdout, check the entire expected frame and require
successful reaping before opening the result through the same read-only
fixture checks. The desktop History Check view is not changed or wired to
backup creation.

## Verify

With the cached Rust/Node toolchains and sibling pinned Rel.AI 1.3.0
comparator (`d3fe775b8f61d858c6e205fba970bc4a21f43376`), run from
`rust-port`:

```sh
cargo build --offline --locked --bin relai-history-backup-fixture \
  --bin relai-history-preflight --bin relai-history-events-preview
cargo test --offline --locked --bin relai-history-backup-fixture
node replay-history-backup-producer.mjs
```

The replay separately captures the same synthetic data with actual release
maintenance. Each standalone backup reproduces four exact released task and
activity pages, with byte-identical inputs after reading. It checks denied
scope/commands and refusal to replace an existing file, including links;
four parallel producers in the same root yield only one publication. Unit
tests verify cleanup after prepublication and atomic installation conflicts.
No real profile, existing database input, restore, release action, or network
is used.
