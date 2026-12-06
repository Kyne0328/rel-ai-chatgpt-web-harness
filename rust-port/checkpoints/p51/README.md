# P51 backend/MCP verification

These [Linux backend checks](../../backend/README.md) use disposable
local fixtures. They cover specific workflows, not full app parity.

## Rust Trace → Read

One stdio session uses local Trace to obtain a definition and two direct
call anchors in a single granted Rust file. Read uses the resulting spans
to verify exact CRLF bytes, UTF-16 positions, and the full source digest.

## Ordinary HTTP

The tagged Snapshot → Read workflow uses ordinary chunked request bodies
and checks each complete response, the returned file label, and exact CRLF
bytes. It does not test unusual or ambiguous request framing.

## JavaScript Related boundary

Tagged Related shows initializer text in its constant declaration preview.
The scoped port does not add that disclosure: it retains the existing named
function previews and keeps the constant case unsupported.

## Directory Read

Snapshot-derived labels drive bounded directory previews, then an exact
nested file read. The stock projector comparison supplies known labels,
not a fresh directory scan. The implementations report different
truncation semantics at the cap: the Rust result identifies known
omissions from the grant, not simply that a cap was reached.

## Rust Hover

Local Hover now recognizes a precisely spelled `pub(crate)` function
in the supported same-file form. It returns structural declaration facts
at a UTF-16 anchor and no function body. This is the bounded fallback,
not a language-server Hover. Other navigation actions and the connector
scope are unchanged.
