# P60: bounded in-memory projection for an already-admitted tidy snapshot

This component is a prerequisite only. It does not add an MCP action or mint any authority. It has no filesystem, process/Git, networking, durable storage, journal, or cleanup side effects; it creates no plan ID. Rust inputs cannot be deserialized from public requests. The in-memory scope identity is private to the result and does not appear in Debug or in candidate rows.

## Tagged behavior carried forward

Stock 1.3.0 (`d3fe775b8f61d858c6e205fba970bc4a21f43376`) `src/bridge/tidy.js:71–94,97–119,122–175` limits candidates before scanning, preserves first-occurrence status traversal, and intersects untracked session files with affirmative exclusive nonconflicting claims. Its released output uses 50 candidates by default, clamps to 1–100, and expires after 15 minutes. An eligible path that is missing or not a regular file consumes a scan slot. Conflicting and pre-existing paths are not candidates. The P59 pinned handler witness independently confirmed that a missing or unknown task baseline returns a refusal, not a successful empty plan. No new stock handler or cleanup command was invoked for P60.

## What this code does and does not prove

* Compares exact owner, workspace alias and workspace-instance identity, task, and snapshot across the request binding, independent admission, and observation. Admitted path labels and fact coverage must match exactly. Unknown baseline/status/claim, incomplete evidence, or contradictory duplicate observations withhold the entire result. Completely verified negative evidence can legitimately produce an empty projection. Identical rows deduplicate at their first occurrence; no other rows spend candidate slots.
* Consumes only supplied file metadata (hash, size, modification instant). Missing or non-regular files are skipped within the scan limit. Unverified current metadata on an eligible selected path fails closed. The observation row cap and lexical path checks are deliberate narrower prerequisites, not stock path policy parity. A future independent producer must prove actual resolved/no-symlink file identity, the current file metadata, protected-path policy, ownership and status, and the provenance/freshness of the shared scope; equal opaque keys are anti-mixing checks, not authentication.
* Caps validity at 900,000 ms and at both the owner window and the snapshot window. A released wire adapter may later handle the tagged JavaScript argument coercions and formatting; the pure component is deliberately typed internally.

**Still open:** independent owner/workspace/task admission producer, trustworthy baseline and exact current status/claim acquisition, private plan/expiry and journal custody, and an end-to-end tagged replay. No release parity or user-visible tool count changes.

Verification: direct compilation of the exact source with Rust 1.95 using `rustc --edition 2024 --test -D warnings owned_tidy_projection.rs` followed by all six tests (intersection/order/skip rules; exact scope/paths; unknown, missing and contradictory evidence; candidate and evidence caps; identity redaction; owner/snapshot/overflow expiry).
