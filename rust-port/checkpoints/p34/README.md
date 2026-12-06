# P34 MCP backend verification

Case-sensitive grouped search with explicit `mode:context` can omit `glob`
when the local stdio grant contains exactly one eligible ordinary file. This
selects the same pinned file as an exact label and never searches the directory
or consults an index. The case-insensitive and inferred-context forms still
require the exact label in a sole-file grant. No connector change.

After building the Linux service, run the [backend search smoke](../../backend/README.md)
for both compact and grouped fixed-literal search over one synthetic Unicode CRLF file.

The following scoped replay checks the new form and the retained explicit-label
form against tagged 1.3.0 with and without Git. It also checks the tool schema,
which calls remain refused, and that a neighboring ungranted file stays unread.

```sh
/path/to/pinned/node rust-port/checkpoints/p34/accept-sole-context-omit-glob.mjs \
  /path/to/tagged-1.3.0 /path/to/prepared-stock /path/to/relai-service \
  SERVICE_SHA256 candidate
```
