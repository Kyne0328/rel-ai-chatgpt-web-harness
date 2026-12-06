# Recorded legacy history import status

A readable history database does not mean the legacy import finished. Rel.AI
1.3.0 can commit readable tasks from old session JSON files while retaining
unsupported records for a retry. The database can pass ordinary catalog
preflight before the first import, during a partial import, and after a later
successful pass.

`relai-history-import-status PRIVATE_FIXTURE_DIR` inspects only an explicitly
created disposable `/tmp/relai-history-import-fixture-*` directory. It must be
canonical and private, with a closed, singly linked `source.sqlite` and no
SQLite sidecars. The existing preflight must recognize a final catalog; no
fallback or recovery runs. A closed SQLite read transaction checks only the
two fixed 1.3.0 import metadata keys. The tool never opens any original session
JSON or recovery copies, enumerates a profile, executes an import, or writes
anything.

- `no_import_recorded`: neither import-ledger key is present. This does not
  establish that legacy history exists or never existed.
- `partial`: the release recorded rejected records during an import pass.
  The count is for that recorded pass, not all remaining archives or files.
- `completion_recorded`: the release stored its completion marker and an
  empty rejection ledger. This is not a completeness check of the original
  files or evidence that raw legacy files were removed.
- `unavailable`: the paired markers are malformed, unsupported, contradictory
  or beyond bounds. No count is emitted. A bad input path or unsafe file also
  fails closed, with no receipt.

Ledger JSON is limited to 64 KiB and at most 128 entries. No filename, reason
text, task, workspace, owner, recovery path, digest, command, or content is
returned. The fixture-only status is not an instruction to retry, change, or
restore an installed profile.

## Offline release replay

With the prepared sibling pinned release and cached toolchains, run from
`rust-port`:

```sh
cargo build --offline --locked --bin relai-history-import-status \
  --bin relai-history-preflight --bin relai-history-events-preview
node replay-history-import-status.mjs
```

The pinned 1.3.0 importer processes only two generated synthetic JSON files in
its own separate disposable comparator. The replay checks a released
maintenance backup from each phase on a separate sealed input for Rust:
no import recorded, partial import, and a completed retry. The existing
release and Rust task/activity pages agree after each recorded pass, despite
preflight saying ready at all three stages. Each Rust read leaves the
sealed database and its fixture unchanged.
