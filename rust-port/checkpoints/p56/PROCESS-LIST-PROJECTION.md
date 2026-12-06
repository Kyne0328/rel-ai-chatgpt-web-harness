# Managed Process List: offline projection component

This component is **not a callable MCP action**. It only projects an immutable,
already-admitted snapshot. The [P55 dependency analysis](../p55/PROCESS-LIST-BLOCKER.md)
still applies: nothing here produces an owner-authoritative roster or authorizes
a caller. It compiles as a private Rust module with no runtime caller, tool
registration or grant changes.

- Exact owner **and** workspace are checked on the snapshot and every record.
  No fallback based on task IDs, a path, or a requester's label. A supplied key
  is not itself authority; keys must come from a separately authorized context.
- The component distinguishes unavailable, stale, and successfully observed
  empty. Scope mismatch, duplicate/bad IDs, inconsistent timestamps and
  oversized input fail closed. It returns only opaque managed IDs, lifecycle
  phases and timestamps; no host PID, command, path, environment, log or owner
  key is exposed in projected rows.
- Default output includes active and orphaned records but no terminal records.
  Terminal status and explicit history selectors follow stock selection.
  Stable sorting preserves source order on equal timestamps. Default order is
  newest start first; the internal terminal-only view uses end when known, then
  start. Results default to 100 and clamp to 1–500 from validated integer input.
  This does not implement JavaScript input coercion or stock full result DTOs.

The [standalone regression](verify-process-list-projection.sh) builds the
detached Rust module with Rust 1.95, runs five local projection tests, runs
seven tagged comparisons through the pinned, permission-restricted P55 fixture,
and compares the actual stock and Rust active count, terminal count and terminal
row order. Stock used synthetic terminal records; active and orphaned rules,
availability, exact scope isolation, bounds and timestamps are Rust component
checks only. No Rust service, live process, real workspace profile, network,
or new permission was involved.
