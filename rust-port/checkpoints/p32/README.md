# P32 MCP backend verification

- Explicit local automatic search can use the released moderate tier for
  21–100 fully observed matches. That requires the exact sole granted file
  and an explicit integer result cap. Partial populations, broader tiers,
  multi-file grants, and connector admission are unchanged.
- The ordinary resource catalog uses the released descriptor keys for its
  existing available workspace rows. The redundant inline cache field is
  removed; the response still has the existing private cache policy.
- Connector Snapshot reports the number of observed skipped files without
  returning their labels. Local stdio output, observed paths, and the
  separate unavailable and omitted counts are unchanged. The Snapshot
  comparison uses the tagged serializer on isolated data, not an entire
  HTTP connector replay.

Build the Linux service using [the backend README](../../backend/README.md).
The new standalone test confirms metadata and exact bytes for one synthetic
file using an artifact link issued and read within the same positive stdio
session. It requires no renderer assets, Node, network, or real user profile:

```sh
python3 rust-port/backend/tests/backend-artifact-smoke.py /path/to/relai-service
```

The public differential test needs the appropriate tagged and prepared stock
checkouts plus the pinned Node executable (its digest is verified):

```sh
/path/to/pinned/node rust-port/checkpoints/p32/accept-exact-moderate-auto.mjs \
  /path/to/tagged-1.3.0 /path/to/prepared-stock /path/to/relai-service \
  SERVICE_SHA256 candidate
```
