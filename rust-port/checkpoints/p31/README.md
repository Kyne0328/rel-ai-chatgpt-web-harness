# P31 backend verification

This group improves existing Linux backend behavior without changing
the released JavaScript app, renderer, installers, or access rules:

- Local stdio can infer grouped search context when a caller omits
  `mode` but provides context options and the exact single granted file.
  Explicit context, automatic search, and existing grant limits are kept.
- Public `/health` uses UTF-8 JSON with a trailing newline. A HEAD request
  reports the byte length of the corresponding GET representation without
  sending a body. Health data and the existing no-store policy are unchanged.
- The connector's Snapshot response omits empty manifest and hint arrays,
  matching the tagged projection. Nonempty arrays and local stdio output
  are unchanged. The Snapshot verification compares DTO fields, not the
  whole HTTP connector implementation.

## Verify locally

Build the Linux service using [the backend README](../../backend/README.md).
The portable smoke runs the existing asset-free stdio tests and optionally
tests public HTTP with an explicitly provided matching asset directory:

```sh
python3 rust-port/backend/tests/backend-transport-smoke.py /path/to/relai-service
python3 rust-port/backend/tests/backend-transport-smoke.py /path/to/relai-service \
  --assets /path/to/matching/public
```

The optional check uses a disposable loopback service and verifies that
public GET/HEAD pairs return the expected metadata and that HEAD sends no
body on the wire. It uses no private routes or real profile.

The exact v1.3.0 context comparison is a separate pinned differential. Its
Node executable digest is verified before it runs:

```sh
/path/to/pinned/node rust-port/checkpoints/p31/accept-inferred-exact-context.mjs \
  /path/to/tagged-1.3.0 /path/to/prepared-stock /path/to/relai-service \
  SERVICE_SHA256 candidate
```
