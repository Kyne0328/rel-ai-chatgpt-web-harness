# Reuse the released-style workspace task cursor on one closed capture

The released Sessions screen's **Load older tasks** action follows
`dashboardTaskHistory` and its ordered cursor. The existing Rust
`HistoryReader::task_page` already follows the release's scoped workspace
history contract: newest update first, ID ascending to break equal
timestamps, and an opaque continuation scoped to the current workspace,
principal, and request kind. No second SQL reader or altered cursor format
is needed for a native workspace list.

For a disposable handoff, start from one private, caller-owned, closed
`source.sqlite` that passed history preflight. The launcher derives exactly
one authorized workspace and principal for the entire list. Use the
existing bounded `kind:"tasks"` request over that source, retaining only
the needed public summary fields. Do not pass an opaque task cursor to
the selected-session activity query. The private fingerprint narrows the
fixture rows; it is not authorization by itself.

## Continuation ownership

- Keep the capture's identity and bounded immutable stamp next to the
  continuation **in memory**. Verify the same owned root, same private
  closed file, and unchanged bytes/identity before and after each child
  read, and keep ownership until the child is reaped. A fresh reader
  process can resume the exact cursor without an open SQLite connection
  if this is still the same capture.
- Discard the saved cursor and restart at page one when the workspace,
  principal, capture/root, or viewed list changes. Invalidate in-flight
  pages on close/hide/switch; don't persist the scope, stamp, or cursor
  across app restarts. Never substitute another file or load a live
  profile when the capture is unavailable.
- The release's cursor deliberately does **not** prove snapshot identity.
  A new capture with the same workspace/principal can accept an old token
  and legitimately omit a task that moved above the old sort position.
  Compare the capture in the owner, not by adding metadata to the wire
  cursor. Do not emit private paths, digests, fingerprints, or decoded
  cursors in UI or status logs.
- Only enable further paging when `hasMore` is true and the response
  contains a new continuation for the same owned selection. A last page
  may still have a nonempty tail cursor. A bounded page can represent only
  some of the tasks requested; its continuation is the one supplied for
  the rows actually shown, not a count or an index inferred by the UI.

The current native History preview is not wired to this handoff. This is
evidence and a contract for later opt-in integration, not permission to
open an arbitrary SQLite path or a full replacement for live dashboard
reconciliation, search, or audit details.

## Offline replay

From `rust-port` with cached pinned Rust/Node, release
`d3fe775b8f61d858c6e205fba970bc4a21f43376`, and its prepared sibling
`baseline-run`:

```sh
cargo build --offline --locked --bin relai-history-preflight --bin relai-history-events-preview
node replay-history-workspace-pagination.mjs
```

The replay makes separately generated synthetic release-maintenance
backups, validates closed copies through the existing preflight, and uses
a new reader process for every page. It checks actual released Sessions
ordering, tied timestamp boundaries and raw sort positions against the
scoped release cursor and Rust page; empty and foreign scopes are not
merged. It also demonstrates why a distinct copy, even of the same bytes,
or a capture where a moved task would be missed, must restart in the
native owner. Small-budget Rust continuation still visits the released
order without duplicates; wire parity for generic budget compaction is
not asserted. No actual profile is accessed and none of the sealed copies'
bytes or members are changed.
