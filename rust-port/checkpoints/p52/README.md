# P52 backend/MCP verification

These [Linux backend checks](../../backend/README.md) use disposable
local fixtures. They verify bounded behavior, not release parity.

## Bounded Read and follow-on tools

- A broad explicitly budgeted range of one large file returns a truthful
  truncation hint. A narrower Read uses the returned line metadata; its
  exact CRLF bytes and full-file digest match. The same large-file request
  without an explicit budget remains unavailable in Rust.
- One HTTP Read returns two exact granted files in request order. Two
  subsequent Searches use the actual returned paths and literals and
  search only the selected file each time.
- Local Rust Hover supplies a declaration location and normalized signature
  without returning source. The subsequent Read uses that location and
  verifies the exact line, UTF-16 positions, and digest.

The JavaScript workflow feeds a verified direct Impact edge into Read
of the already-granted importer's first line. Named, default, and namespace
forms match the tagged distinct edge, exact header bytes, and full digest.
No fixture code runs.

## Architecture and diagnostics

Ordinary local Architecture matches tagged module counts, test-file
counts, languages, and likely-entry filename hints for the same exact
source set. Rust reports only those granted filenames, not a repository
graph, manifest analysis, or runtime entry points.

Ordinary Diagnostics remains open. Even the stock metadata-only variant
uses a repository index for its inventory. No diagnostic providers or
project commands ran, and no repository access was expanded.

No product source changed. The new checks were run on the exact P51 Linux
executable; its earlier 110 passing checks are carried forward rather
than represented as a fresh rebuild.
