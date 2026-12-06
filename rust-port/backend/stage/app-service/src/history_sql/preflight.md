# Closed history upgrade preflight

This is metadata-only and read-only. It examines the fixed `source.sqlite` in an explicitly supplied private disposable directory. It does not search profiles, start a migration, open live WAL, create a backup, resume a transaction, delete any rows, schedule work, or send data.

```sh
cargo build --offline --locked --bin relai-history-preflight
cargo clippy --offline --locked --bin relai-history-preflight -- -D warnings
node replay-history-preflight.mjs
node replay-history-released-search-catalog.mjs # Also build relai-history-report for this replay.
```

Use the pinned Node toolchain and installed sibling `baseline-run` comparator. The fixture generator reads migration SQL from the pinned `baseline-1.3.0` source; any released startup that writes runs only on a separate disposable test copy. With a custom Cargo target, point `RELAI_HISTORY_PREFLIGHT_BIN` to the binary.

Run `relai-history-preflight PRIVATE_FIXTURE_DIR`. The directory and database must be canonical, private, singly linked where applicable, within the snapshot size limit, and free of sidecars. No metadata is read from unrecognized catalogs. The JSON status uses stable reasons, not raw marker text or task payloads:

- **not_final:** a recognized extension-5 catalog with matching predecessor metadata. The released migration can upgrade such a predecessor, but the preflight neither opens its projected history nor upgrades it.
- **ready:** one of the four exact known extension-6 catalogs with schema 2/extension 6. Each of the base and legacy-native-retained catalogs has two forms: before and after the release's first event search initializes auxiliary SQLite objects. A partially present or modified optional schema does not qualify. This means metadata and integrity preflight passed, not that any caller has permission to read scoped history or that all payloads are supported.
- **refused:** unknown catalog, future or malformed markers, failed integrity, or a catalog/marker contradiction. No downgrade, repair or fallback is attempted. The parser intentionally requires canonical integer markers rather than all forms of the release's JavaScript number coercion.

The replay injects an interruption into the real 1.3.0 extension-6 migration on a throwaway comparator, proves backfill/DDL/markers rolled back, and seals a copy without the fault injector. It also covers the release accepting final markers while still lacking projections, which this preflight refuses. These are offline fixture checks, not production recovery validation.

The optional-search replay uses the real released search operation to initialize
each complete catalog on a disposable comparator. The preflight never
initiates that operation or queries the auxiliary index for any history data.
