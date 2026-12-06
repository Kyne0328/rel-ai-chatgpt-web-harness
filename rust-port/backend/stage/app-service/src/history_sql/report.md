# Offline scoped history report

The Linux-tested operator preview is read-only and accepts only exact SQLite catalogs from supported fixture migration paths under the fixed name `upgraded.sqlite`. It does not look up an application profile, create an upgrade, delete any rows, or connect to a service.

```sh
cargo build --offline --locked --bin relai-history-upgrade-preview --bin relai-history-report
cargo test --offline --locked --lib history_report::tests
node replay-history-report.mjs
node replay-history-legacy-native.mjs
node replay-history-released-search-catalog.mjs # Also build relai-history-preflight for this replay.
```

To inspect a caller-owned disposable fixture, invoke `relai-history-report PRIVATE_FIXTURE_DIR WORKSPACE PRINCIPAL_FINGERPRINT NOW_MS [DAYS [BUDGET_BYTES]]`. Use the fixture's workspace alias and scoped fingerprint, not a token. Defaults are 180 days and 1 GiB of logical history bytes. The clock is explicit for reproducibility.

- Before/after totals refer to stored task rows, stored event rows, and their logical UTF-8 payload bytes. They are not file size estimates. Older retained events still count even when omitted by the latest task snapshot.
- The release's retention budget applies to the entire database. The preview evaluates that policy over the fixture, then shows only effects for the selected workspace and principal. Orphan integrity rows without a scoped task are not reported.
- Recent tasks/events are the pre-retention public-shaped samples, not simulated post-retention pages. Each sample has at most five items, no raw records, no cursors, and a flag when more entries or further detail were omitted. Output is capped at 8192 bytes.
- The operator must control the private source directory and keep writers out. A fingerprint is a local row filter, not authentication. This tool rejects any catalog outside four exact fingerprints: the 2/6 schema reached by the Rust extension-5 fixture upgrade, the tested 1.3.0 v1→2/6 migration with both documented native-task tables retained, and each of those after the release initialized its complete optional search projection. Neither retained legacy rows nor auxiliary search data are queried for the report. A different optional table, trigger, or DDL is not accepted. This is not a deployment or production safety guarantee.
