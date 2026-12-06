# P37 backend/MCP verification

- Ordinary Inspect locates a plain top-level Rust constant or immutable
  static when it is the only item in an already-granted ordinary file and
  has an explicit scalar type and simple literal initializer. The response
  reports declaration metadata, not the initializer or its value.
- Large bounded reads of the sole granted file accept explicit compact
  guidance, adding the existing short advisory without changing read limits.
- Grouped context preserves real replacement characters in valid UTF-8,
  including when the first matching line fits. Malformed bytes are still refused.
- Workspace Tree and Inspect sort already-observed labels on vetted ASCII
  pages in the tagged default English per-directory order. Unsupported labels
  retain their previous order. This does not change which files are observed.
- Already refused ordinary opening discovery requests may identify the
  requested revision when it is a bounded date-shaped token. Acceptance
  rules and later errors are unchanged.
- Public static HEAD responses report the matching GET byte count but send
  no body. This corrects the Rust representation metadata; stock omitted
  this HEAD header. GET, Range handling and private access are unchanged.

## Run the Linux checks

Use [the backend build and smoke instructions](../../backend/README.md).
`backend-inspect-smoke.py` runs without assets. To check asset lengths, run
`backend-transport-smoke.py` with matching `--assets`. The focused
`backend-static-head-smoke.py` additionally takes `--prior`, `--prior-sha256`,
`--service`, `--sha256` and `--assets` (use P36 as prior).

Each `accept-*.mjs` accepts the absolute tagged checkout, matching prepared
stock checkout, candidate Linux binary, candidate SHA-256 and `candidate`
mode, in that order. Run them with the pinned Node 26.8.2. The two Python
acceptance scripts also accept explicit stock and prior reference paths;
see `--help`. These are scoped tests, not full tool or platform parity.
