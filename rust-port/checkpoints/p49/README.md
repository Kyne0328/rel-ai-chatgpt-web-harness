# P49 backend/MCP verification

These [Linux backend checks](../../backend/README.md) use disposable
local fixtures. They cover specific workflows, not full app parity.

## Read guidance

The tagged replay compares full, compact, and suppressed guidance for a
small TypeScript file with ordinary and dense template interpolation markers.
The existing exact file scope, source bytes, and digest are unchanged.

## Source spans and exact reads

The Rust portable smoke follows the path and line span returned by Inspect
for a crate-visible scalar. It verifies both UTF-16 endpoints, the exact
CRLF range, and the full-file digest. The HTTP replay independently feeds
the actual Search match into Read on both implementations and verifies the
matching line bytes and stable response fields.

## JavaScript namespace imports

Impact recognizes one semicolon-terminated first-line namespace import
from the exact already-granted sibling. It reports one distinct direct
dependency edge. The existing named, default, and re-export receipts are
unchanged. This is not semantic or transitive resolution.

## TypeScript declaration-only files

Local Inspect can also locate an interface or type alias in an exact,
already-granted ordinary `.ts` file when the entire file is within the
supported declaration-only syntax. The `.d.ts` path remains available.
It returns coordinates and a full-file digest, not the source or types.
Executable or mixed-code files, imports, and `.tsx` are outside this
subset. HTTP connector and Dashboard inventories are unchanged.

## Ordinary Git diff remains open

A disposable Git repository with both staged and unstaged changes is
readable through ordinary MCP. The ordinary Rust catalog does not yet
offer the released Git diff action. The test verifies this boundary
without using a private route or changing the repository.
