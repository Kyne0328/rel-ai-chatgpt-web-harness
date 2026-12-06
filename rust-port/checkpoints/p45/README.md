# P45 backend/MCP verification

- Ordinary local Rust Inspect recognizes the literal `pub(crate)` spelling
  for a sole plain trait in a visible, already-granted file. It reports the
  original declaration location and source digest. It does not report method
  names or bodies, inspect more files, resolve types, or change grant rules.
- A complete compact HTTP Read of two exact file grants now omits the empty
  `skipped` list, as v1.3.0 does. The internal receipt is unchanged and still
  reaches its evidence recorder before the HTTP projection. The adapter
  leaves incomplete, truncated, empty, or non-file results unchanged.
  Two tagged comparisons check request order, end-only ranges, exact Unicode
  and CRLF bytes, digests, and the compact write hint.
- The configured Dashboard Projects list smoke covers empty and four-project
  profiles, including source-only and deduplicated multi-root metadata. It
  does not inspect or traverse project files.
- One ordinary MCP session discovers resources and reads the returned
  Inspect and Tree URIs. Shared labels and nested manifest hints match
  the tag; complete descriptor and caching parity are not claimed.
- HTTP Search still returns its explicit empty match list and scoped selector
  metadata when the search succeeds with no hits. The replay checks the stock
  omission and the Rust contract without widening the search scope.
- Multiline JavaScript Related is still open. The current Rust path exposes
  only first-line headers; the tagged lexical previews can look identical
  even when a later line points to a different target. The probe preserves
  two supported first-line cases and distinguishes the unsupported form.

The [backend build](../../backend/README.md) covers scoped Linux workflows.
These checks do not establish full v1.3.0 parity or platform release readiness.

Portable smokes run with Python 3 and a compiled Linux service. The compact
HTTP range smoke takes the service path, `--sha256`, `--assets` and
`--expect-skipped-absent`. The Projects list smoke uses `--service`,
`--sha256`, and `--assets`. Tagged comparisons need the pinned Node 26.8.2
runtime, the v1.3.0 checkout, its prepared dependencies, and the verified
Rust executable. HTTP comparisons also need matching renderer assets.

The asset-free navigation resource smoke takes the service path and
`--sha256`. Optional `--tag`, `--stock`, and `--node` enable stock comparison.
