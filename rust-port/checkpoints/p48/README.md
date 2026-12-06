# P48 backend/MCP verification

These [Linux backend](../../backend/README.md) checks use disposable local
fixtures. They verify specific behaviors, not full v1.3.0 or platform parity.

## Reading scoped files

The same-file range replay verifies request order, end-of-file clamping,
open endpoints, and genuine terminal blank lines versus beyond-EOF empty
results. Six tagged batches cover 21 ranges on one exact grant.

The portable TypeScript workflow uses the path and entire declaration span
returned by local Inspect in a subsequent Read. It checks both UTF-16
endpoints, exact CRLF bytes, and the full-file digest.

## Exact HTTP Search

A dotted filename selects one of two granted files with similar names.
Literal punctuation and case-sensitive or ASCII-only case-folded matches
retain the original preview text. There is no wildcard or Unicode-folding
claim.

## Installed release notes

The read-only backend route returns the complete installed v1.3.0 release
notes, verified against the tagged representation. The test does not invoke
an updater, contact a provider, or install anything.

## JavaScript Impact

Impact now recognizes one semicolon-terminated first-line default import
of an already-granted exact sibling JavaScript file. It returns one distinct
direct edge, not full project impact or semantic import resolution. The
previous named imports and re-exports retain their existing results.

## Rust declaration lookup

Local Inspect recognizes one supported standalone `pub(crate)` scalar
constant or immutable static in a visible exact file grant. It returns
declaration coordinates and a file digest, not the initializer or type
contents. Existing scalar-group limits and connector coverage are unchanged.
