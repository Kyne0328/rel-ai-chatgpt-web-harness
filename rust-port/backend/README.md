# Rel.AI Rust backend (Linux development build)

This directory holds the Rust MCP service that has not yet moved to
canonical production paths. The branch is the migration boundary. The
[read-only native Config Doctor](../../crates/relai-config-doctor) now
builds from the canonical crate at the repository root. Doctor, the developer
configuration CLI, and this service share configuration normalization, path
checks, and bounded read-only configuration access through
[`relai-config-domain`](../../crates/relai-config-domain). Configuration
mutation and service admission still belong to the application. The npm CLI and
MCP service entry points still use JavaScript; the standalone Rust
Doctor does not replace the broader JavaScript configuration command.

On Linux x86_64 with Rust 1.95 and a C compiler for the bundled SQLite
dependency, build the Rust service from the repository root:

```sh
cargo build --locked \
  --manifest-path rust-port/backend/stage/app-service/Cargo.toml \
  --features extensions-installed-read-preview,released-rust-references \
  --bin relai-service
```

You can run the resulting `relai-service --help` without a profile or
dashboard assets. The live dashboard also requires the matched renderer assets;
this source import is not an installer. Use a disposable profile and fixtures
for testing. The underlying MCP tool families and local-path permissions are
not all ported. The initial [P28 comparisons](../checkpoints/p28) describe the starting baseline.

The source includes sibling path dependencies required for this build.
Binaries, local user profiles, caches, historic work logs and archived payloads
are not part of this subtree. No Windows, macOS or desktop GUI parity claim.

## Verified MCP baseline

The [P85 coverage table](../checkpoints/p85/P85-COVERAGE.md) and
[action-by-action ledger](../checkpoints/p85/p85-binding-ledger.json) list
what passed on the P85 Linux MCP baseline. They cover bounded cases,
not full release parity.

## Local smoke tests

To check a local build without dashboard assets or a real profile, run
this from the repository root. Set `service` to the path of the binary
you built.

```sh
service=/path/to/relai-service
for fixture in transport workflow modern-stdio-session artifact-restart parallel-sessions; do
  python3 "rust-port/backend/tests/backend-$fixture-smoke.py" "$service" || exit
done
```

This verifies local stdio startup and file workflows, modern session
handling, artifact lifetime across restarts, and two concurrent scoped
sessions. The scripts create temporary profiles and fixture files.
It does not run the full tagged comparison suite.

### Individual checks

After building, pass the service binary to
`python3 rust-port/backend/tests/backend-smoke.py /path/to/relai-service`.
The smoke uses disposable local stdio fixtures and does not need renderer
assets or network access. See [P29 backend verification](../checkpoints/p29).

For a positive file-read check without renderer assets, also run
`python3 rust-port/backend/tests/backend-granted-read-smoke.py /path/to/relai-service`.
See [P30 backend verification](../checkpoints/p30) for the tagged
file-range replay and the scope of the Snapshot check.

To run both local stdio smokes together, or add a public HTTP check when
you already have matching renderer assets, use
`python3 rust-port/backend/tests/backend-transport-smoke.py /path/to/relai-service`.
See [P31 backend verification](../checkpoints/p31) for the optional assets flag.

The additional file-resource smoke verifies metadata and exact contents
from one synthetic local grant:
`python3 rust-port/backend/tests/backend-artifact-smoke.py /path/to/relai-service`.
See [P32 backend verification](../checkpoints/p32) for search and metadata scope.

A standalone fixed-literal search smoke is also available:
`python3 rust-port/backend/tests/backend-search-smoke.py /path/to/relai-service`.
See [P33 backend verification](../checkpoints/p33) for the context search replay.
The same smoke now checks grouped case-sensitive context without a selector
on the sole ordinary grant. See [P34 backend verification](../checkpoints/p34).

The granted-read smoke also exercises a bounded prefix of a larger
explicitly granted file. See [P35 backend verification](../checkpoints/p35).

The asset-free Snapshot smoke uses one disposable workspace with a few exact
grants: `python3 rust-port/backend/tests/backend-snapshot-smoke.py /path/to/relai-service`.
See [P36 backend verification](../checkpoints/p36) and the
[P35 coverage ledger](../checkpoints/p36/P35-COVERAGE.md).

The Inspect smoke checks one known top-level Rust declaration through
ordinary stdio. The optional HTTP transport smoke checks the declared HEAD
lengths of matching public assets. See [P37 verification](../checkpoints/p37).

For an end-to-end stdio check, run
`python3 rust-port/backend/tests/backend-workflow-smoke.py /path/to/relai-service`.
The [P38 notes](../checkpoints/p38) also cover a clean profile restart and
the read-only configuration Doctor.

The [P82 release comparison](../checkpoints/p82/README.md) follows grouped
Search through Definition and exact Read in one connection. Unlike the
portable smoke above, it requires a prepared 1.3.0 checkout, Node 26.8.2,
and the SHA-256 of the Rust service being verified.

The [P39 notes](../checkpoints/p39) cover two ordinary-session artifact
smokes: UTF-8 artifacts across clean starts and exact checked PNG bytes.

The [P40 JavaScript navigation smoke](../checkpoints/p40) follows a named
import between two exact file grants, then reads only the returned header ranges.

The [P41 checks](../checkpoints/p41) include ordinary Rust References→Read
and a positive local HTTP connector Read against one exact grant.

The [P42 local HTTP workflow smoke](../checkpoints/p42) uses two temporary
file grants and feeds an observed Snapshot label into Read.

The [P43 checks](../checkpoints/p43) cover exact Definition→Read and
multi-file range workflows. See the dated [P42 coverage ledger](../checkpoints/p43/P42-COVERAGE.md)
for the bounded action-by-action evidence inventory.

The [P44 checks](../checkpoints/p44) include an asset-free overlapping-session
smoke: `python3 rust-port/backend/tests/backend-parallel-sessions-smoke.py /path/to/relai-service`.

The [P45 checks](../checkpoints/p45) cover plain crate-visible Rust trait
locations, two-file compact HTTP ranges, and configured Projects metadata.
