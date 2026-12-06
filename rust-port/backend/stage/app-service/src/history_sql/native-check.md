# Native History Check, synthetic only

This prototype runs the existing closed-snapshot preflight from a native desktop
fixture. It does not accept a real application profile, paths in arguments,
custom SQL, existing SQLite snapshots, or a restore/migrate command. There is
no database discovery, network, user configuration, merge, backup, or repair.

## Build and test

With the pinned cached Rust and Node toolchains, run from `rust-port`:

```sh
cargo build --offline --locked --bin relai-history-native-fixture
node replay-history-native-fixture.mjs
```

The replay uses release `1.3.0` at
`d3fe775b8f61d858c6e205fba970bc4a21f43376` and the sibling prepared
`baseline-run`. It verifies exact receipt bytes, predecessor SQL lineage,
real release completion and rollback on **different synthetic databases**,
future marker refusal, and the deliberate fail-closed handling of an
extension-6 marker without the required history tables. Run
`replay-history-preflight.mjs` separately for the underlying input safety
and unchanged original data checks.

`native_fixture_extension_5.sql` concatenates the exact release constants
`META_SCHEMA_SQL`, `SCHEMA_V1_SQL`, `SCHEMA_V2_SQL`, `SCHEMA_V3_SQL`, and
`SCHEMA_V5_SQL` from `src/stateDatabase.ts`. Release version 4 in this
migration sequence is a no-op. The known completed fixture also uses the
existing pinned `extension_6.sql`. Both are attributed in the neighboring
LICENSE and NOTICE. No release JS or Node is needed by the built helper.

## Invocation and receipt

The trusted desktop preview launcher supplies **only** a fixed preset and
sets the child's cwd to a freshly created, empty, own-user mode-0700
directory directly under canonical `/tmp`, named
`relai-native-history-fixture-<random suffix>`. Stdin is ignored. Nothing
else is passed down or read. The helper constructs one disposable bounded
`source.sqlite` using a fixed synthetic row, closes it, runs the existing
read-only preflight, checks that contents and directory members did not
change, and removes its synthetic file before returning. Keep the directory
isolated from other programs under the same OS identity. The launcher
removes the owned directory and any leftover sample following cancellation
and confirmed child exit. There is no shared or packaged profile state.

The launcher pins the helper SHA-256, bounds the single stdout frame
to at most 512 bytes, requires a normal zero exit, and matches the whole
receipt against the requested preset before rendering a typed status.
The only success output is one compact UTF-8 JSON object followed by a
newline. It contains fixed keys `contractVersion=1`, `fixtureOnly=true`,
`readOnly=true`, `sourceUnchanged=true`, `schemaVersion=2`,
`preset`, `extensionSchemaVersion`, `assessment`, `reason`, and
`historyReadable`. The last field is true only for `ready`.

| Preset | Extension | Assessment | Reason |
| --- | ---: | --- | --- |
| ready | 6 | ready | supported_closed_snapshot |
| pending | 5 | not_final | known_extension_upgrade_pending |
| future | 99 | refused | future_extension_schema |
| contradiction | 6 | refused | marker_catalog_contradiction |

Example exact frame (omitting the final newline in this block):

```json
{"assessment":"ready","contractVersion":1,"extensionSchemaVersion":6,"fixtureOnly":true,"historyReadable":true,"preset":"ready","readOnly":true,"reason":"supported_closed_snapshot","schemaVersion":2,"sourceUnchanged":true}
```

A refused *assessment* is a valid checked fixture result, not a launch
failure. Invalid scope/preset and execution failures are separately nonzero
with no receipt. This verifies only sample readability at the catalog and
metadata level, not read access to a live profile, the application's overall
health, or restore readiness.
