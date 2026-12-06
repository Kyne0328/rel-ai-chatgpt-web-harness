# P46 backend/MCP verification

The [Linux backend build](../../backend/README.md) is checked against disposable
fixtures and selected v1.3.0 results. These checks aren't full application or
cross-platform parity.

## Whole-file Read

The tagged replay checks successful canonical whole-file reads, including
a zero-byte document, CRLF, UTF-8 without a final newline, and a BOM with a
literal carriage return. Each run grants only the same one fixture file.
The stable byte counts, source hashes and returned contents are checked
without editing or normalizing the file.

## Search → Read

The portable stdio smoke opens one ordinary session. A grouped literal Search
finds two hits in a merged context window; the smoke uses that returned label
and range to read the exact CRLF bytes. It checks the Search preview's LF form,
the source digest, and the UTF-16 positions computed from the two views. Search
does not expose explicit columns.

## Connection display and TypeScript coverage

The Dashboard connection smoke verifies that a mounted local listener can
report ready without claiming ChatGPT is connected. It starts no client and
uses no user profiles.

The TypeScript probe records a remaining gap: v1.3.0 returns interface and
type alias locations, but ordinary Rust Inspect does not yet offer that action
for TypeScript grants. Ordinary Read still works for those same exact files.
The separate declaration preview is not evidence for the ordinary tool.

## Direct JavaScript Impact

Impact now reports a single direct edge for an explicit first-line named
re-export, including one renamed binding, between two already-granted sibling
JavaScript files. It checks the exact literal filename. It does not resolve
modules, follow additional files, return source, or change the Related action.
The tagged replay checks the distinct edge and shared metadata. Some stock
ordinary imports report the same edge twice; Rust still reports it once.

## HTTP Snapshot → Search

The loopback replay uses the label actually returned by Snapshot to select one
of two granted files. Both files contain the same literal; only the selected
file is searched. Returned line numbers and UTF-8 previews match the tag.
The replay derives byte positions from each preview; no wire byte offset is
claimed. A physically present ungranted neighbor is not disclosed.
