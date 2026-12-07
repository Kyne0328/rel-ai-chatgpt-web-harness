# Process records

This internal Rust library folds complete, in-memory process history into a
read-only list projection. The caller is responsible for independently proving
the owner, workspace, latest generation/revision, and completeness. The library
distinguishes unknown, stale, and observed-empty snapshots; it cannot create an
authoritative snapshot or translate a record ID into a host process.

The library has no third-party dependencies, uses `no_std` with `alloc`, and
has no process manager, filesystem access, network API, or MCP registration.
The staged backend uses it in contract tests. The pinned Linux local stdio
helper uses its list projection for bounded, already-authorized Process
List snapshots. The host still owns process lifecycle, access checks and
the public process record. This does not migrate other Process actions.

```sh
cargo test --offline --locked --manifest-path crates/relai-process-records/Cargo.toml
cargo test --offline --locked --manifest-path rust-port/backend/stage/app-service/Cargo.toml --test process_records_contract
```
