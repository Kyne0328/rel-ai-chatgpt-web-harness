# Rel.AI Rust port: backend checkpoint P28

The compatibility reference is Rel.AI MCP 1.3.0, commit
`d3fe775b8f61d858c6e205fba970bc4a21f43376`. This development branch does
not replace the released JavaScript app. These are source deltas and
synthetic-fixture tests from the Rust backend port, not a standalone
Rust checkout, release, or installer.

## Verified on Linux

- **Automatic MCP search:** The default and explicit automatic search modes
  work with a single already-granted file. Seven previously refused cases
  now match the release. Three previous behavior controls and 19 refusal
  cases passed.
- **Public HTTP HEAD:** Health, favicon, and two bundled assets matched the
  release status. No response body was sent. The private Dashboard GET
  flow was unchanged.
- **Configuration:** POSIX normalization preserves an explicit trailing
  separator and de-duplicates equivalent workspace source paths while
  retaining the first spelling. Both integrated Rust tests passed.
  Fourteen focused comparisons matched the tagged implementation.
- **Retained file-read regression:** Seven ranged reads, seven prior
  selector cases and 12 out-of-scope refusals passed.

The complete backend/MCP parity suite has not passed. The frontend,
desktop shell and installers are outside this checkpoint.

## Source and replay

The patches apply to the matching P27 Rust development source, not the
tagged JavaScript tree. Apply `public-head.patch` and
`p28-sole-file-auto-search.patch` with `patch -p1` at the Rust layout root
(containing `app-service`), and `config-paths.patch` with `patch -p1` from
the Rust `app-service` root. The normalizer tests are in the config patch
(test filter `posix_config_path_tests`).

The two service replays use the pinned tag, an equivalent prepared stock
checkout with dependencies installed, and local Rust service binaries
built from the matching Rust checkout. They create their own disposable
fixtures and do not require a real profile or a hosted MCP service.
Run with the repository's pinned Node version:

```sh
node check-stock-head.mjs TAGGED_CHECKOUT PREPARED_STOCK P27_SERVICE P28_SERVICE PUBLIC_ASSETS
node accept-sole-file-auto-search.mjs TAGGED_CHECKOUT PREPARED_STOCK P28_SERVICE P28_SHA256 candidate
```
