# P35 MCP backend verification

For a sole explicitly granted ordinary text file, the bounded local stdio
large-file read form now accepts an end line without a start line. This
starts at line 1 for either the single-path or ordered `ranges` form. Eight
distinct windows, 256 requested lines, the 16 KiB aggregate request budget,
and the 256 KiB file limit are unchanged. An open-ended window is still not
eligible for this fallback. No connector or multi-file grant change.

Run the [granted-read smoke](../../backend/README.md) for both a small
explicit range and a large finite UTF-8 prefix on isolated Linux stdio.
The strict replay compares the new and retained forms and refusal controls
with the exact tagged 1.3.0 tool:

```sh
/path/to/pinned/node rust-port/checkpoints/p35/accept-bounded-prefix.mjs \
  /path/to/tagged-1.3.0 /path/to/prepared-stock /path/to/relai-service \
  SERVICE_SHA256 candidate
```
