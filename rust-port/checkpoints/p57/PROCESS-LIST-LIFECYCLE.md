# In-memory lifecycle fold for the private process projection

This is an offline component, not Process List as an MCP action. It does not
start jobs, inspect the OS, persist process history, or supply authority.
The [P55 blocker](../p55/PROCESS-LIST-BLOCKER.md) remains open: an authorized
lifecycle owner must supply the complete, redacted evidence. The
[P56 projector](../p56/PROCESS-LIST-PROJECTION.md) is the downstream consumer.

- The caller supplies an independently admitted owner, workspace, generation,
  and revision. The batch must cover revisions 1 through the exact watermark
  with no gaps, duplicates, or foreign-scope events. Revision 0 can describe
  a genuinely known-empty generation only when completeness is explicit.
- The fold accepts an explicit registration and conservative forward phase
  transitions, preserving the first-seen order of IDs. It does not guess prior
  state from a later event. A terminal ID cannot transition or be registered
  again in the same generation. An orphan can only settle to a terminal phase.
  An independently authorized generation handoff is outside this component.
- Missing/incoherent, wrong-scope, prefix-only, ahead-of-fence, oversized, and
  invalid history returns unavailable without partial rows. A valid older
  marker or expired observation is stale. Per-ID timestamps must not move
  backwards or appear after the observation.
- A valid roster can lend a P56 immutable snapshot. The projection continues
  to apply its exact scope, age, filter, ordering and redaction checks. Owner
  and workspace keys are not formatted by Debug implementations or exposed
  in projected rows.

The [standalone regression](verify-process-roster-lifecycle.sh) runs six new
synthetic history tests and the five retained P56 component tests. The tests
exercise the real fold-to-projection path, genuine complete-empty versus a
broken prefix, gaps/duplicate/reordered revisions, scope and generation
boundaries, expiry, terminal non-reopening, and bounds. These are not tests
of the Rust service, new MCP authorization, or stock process lifecycle parity.
