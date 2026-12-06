# P33 MCP backend verification

- Explicit grouped context search accepts `ignoreCase:true` when the
  literal and bounded sole-file contents are ASCII, and the requested
  label exactly matches the existing ordinary grant. The returned
  excerpts retain their original case. Inferred context, automatic
  mode, multi-file grants and connector routing are unchanged.
- The ordinary no-grant stdio workspace summary displays allowed ASCII
  aliases in the tagged default English order. Only display order
  changes: workspace resolution, selection, HTTP and grant replies
  are unchanged. Unsupported alias spellings retain the previous order.

After building the Linux service using [the backend README](../../backend/README.md),
run the positive fixed-literal search smoke with Python and the linked service:

```sh
python3 rust-port/backend/tests/backend-search-smoke.py /path/to/relai-service
```

It checks ordered Unicode matches in one explicitly granted synthetic CRLF
file. No renderer assets, real profile, or network is needed.

For the scoped context comparison against tagged 1.3.0, use its exact prepared
Node runtime and a candidate service with a verified digest:

```sh
/path/to/pinned/node rust-port/checkpoints/p33/accept-sole-ascii-context.mjs \
  /path/to/tagged-1.3.0 /path/to/prepared-stock /path/to/relai-service \
  SERVICE_SHA256 candidate
```
