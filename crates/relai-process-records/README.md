# Process records

This internal Rust library folds complete, in-memory process history into a
read-only list projection. The caller is responsible for independently proving
the owner, workspace, latest generation/revision, and completeness. The library
distinguishes unknown, stale, and observed-empty snapshots; it cannot create an
authoritative snapshot or translate a record ID into a host process.

The library has no third-party dependencies, uses `no_std` with `alloc`, and
has no process manager, filesystem access, network API, or MCP registration.
The backend lists it as a development dependency to check the shared contract.
It is not a runtime cutover of the Process action family.

```sh
cargo test --offline --locked --manifest-path crates/relai-process-records/Cargo.toml
cargo test --offline --locked --manifest-path rust-port/backend/stage/app-service/Cargo.toml --test process_records_contract
```
