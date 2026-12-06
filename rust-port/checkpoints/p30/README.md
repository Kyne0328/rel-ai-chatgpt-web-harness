# P30 MCP backend verification

This group extends three existing workflows without changing the renderer,
desktop, installers, configuration permission model, or network settings.

- Local stdio file reads can return up to eight distinct explicit ranges
  from the one file already granted to the session, in request order. The
  large-file reader scans once and keeps the existing input, line, and
  selected-byte limits. A multi-file grant is not widened.
- Ordinary discovery, resource and tool metadata include the existing
  released project's public website. This does not add capabilities,
  change session permissions, or claim the full released tool surface.
- The connector Snapshot response caps its already-collected file-label list
  at the released 4 KiB JSON budget and reports returned and omitted counts.
  This does not alter the selected or observed files, or the local stdio
  output. Snapshot evidence is a tagged response projection comparison,
  not a full HTTP parity claim.

## Run from a checkout

Build the Linux service using [the backend README](../../backend/README.md).
The two companion tests need only Python and the compiled service:

```sh
python3 rust-port/backend/tests/backend-smoke.py /path/to/relai-service
python3 rust-port/backend/tests/backend-granted-read-smoke.py /path/to/relai-service
```

The granted-read test uses a disposable config, a single synthetic file and
a short UTF-8 line. Both tests run through ordinary stdio without renderer
assets, a real user account, or a hosted server.

For the exact ordered-range comparison, use the matching tagged 1.3.0 tree,
the corresponding prepared Node checkout, and the pinned Node executable
whose digest is checked by the replay:

```sh
/path/to/pinned/node rust-port/checkpoints/p30/accept-ordered-large-ranges.mjs \
  /path/to/tagged-1.3.0 /path/to/prepared-stock /path/to/relai-service \
  SERVICE_SHA256 candidate
```
