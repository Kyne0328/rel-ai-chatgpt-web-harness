# P50 backend/MCP verification

These [Linux backend checks](../../backend/README.md) use disposable local
fixtures. They cover scoped behaviors, not full application parity.

## Read guidance

The suffixless Makefile replay checks compact guidance at exactly 180 lines,
with smaller controls and inert placeholders. It compares original bytes,
digests, and all guidance modes. No file content is executed.

## TypeScript declaration-to-Read workflow

Two metadata-only lookups in one ordinary declaration-only `.ts` file
return interface and type alias spans. The smoke uses both returned spans
in one Read and verifies UTF-16 positions, exact CRLF bytes, the source
digest, and exclusion of intervening lines.

## Rust alias lookup

Local Inspect can locate a standalone plain scalar type alias with the
exact `pub(crate)` spelling in a visible already-granted Rust file.
The tool returns declaration coordinates and digest, not the type text.
The existing HTTP connector symbol subset stays unchanged.

## Ordered HTTP keep-alive

On one HTTP/1.1 connection, the smoke passes a returned Snapshot label
to Read, then uses the returned text and label for fixed Search. It
verifies reuse of the same socket, complete responses, CRLF bytes,
and a clean close after the final call. This tests transport reuse,
not persistent MCP sessions.

## Git diff scope

The ordinary configured Rust Read grant authorizes exact working files.
It does not authorize reads of the index or HEAD. Existing private review
paths do not grant that authority to ordinary MCP callers; ordinary Git
diff remains unported. No permissions changed in this checkpoint.

## JavaScript side-effect import metadata

Impact now reports one distinct direct edge for a terminated first-line
bare import of an already-granted exact sibling. It does not execute or
resolve the module, read other files, or change Related. Earlier named,
default, namespace, and re-export observations remain verified.
