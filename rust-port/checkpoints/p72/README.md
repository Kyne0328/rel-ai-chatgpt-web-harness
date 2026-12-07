# P72 backend and MCP behavior

The [coverage table](P72-COVERAGE.md) separates scoped Linux evidence
from release parity. Existing grants and content-read limits are unchanged.

| Change | Linked acceptance check | Scope |
| --- | --- | --- |
| Fixed Search infers context for a literal tab on one exact granted path. | [Sole-file inferred tab](accept-sole-inferred-tab-context.mjs) | Requires the exact label and an explicit context option; same case and output limits. |
| Rust Trace follows a direct call to a one-parameter scalar function. | [Scalar-parameter Trace](accept-scalar-parameter-trace.mjs) | Same-file structural observations, boolean and integer literals; no repository graph or provider. |
| TypeScript Impact recognizes a multiline named import from an exact granted sibling. | [Multiline named Impact](accept-typescript-multiline-named-impact.mjs) | One to four value names; same bounded prefix, no resolution or execution. |
| Read refreshes receipts across the file-size cap during one session. | [Read cap transition](accept-read-across-cap-transition.mjs) | Verification only; same inode grows then shrinks, and unbounded or mixed requests stay refused. |
| An HTTP client recovers after Read clips a long line without splitting Unicode. | [Clipped HTTP Read recovery](http-clipped-read-recovery-roundtrip.mjs) | Verification only; select the returned path and lines, then Search the exact tail. |
| Workspace Profile recognizes large, exact granted root lockfiles. | [Large lockfile metadata](accept-large-lockfile-profile.py) | File name only; ordinary Read, Snapshot and Tree limits remain unchanged. |

Retained scalar navigation checks continue to assert the separately
unsupported depth-two Trace; the exact previously refused direct calls are
compared with tagged v1.3.0 in the new Trace gate.

The [retained tab check](accept-inferred-tab-context.mjs) compares the
exact old single-file request with tagged stock and still refuses it
without an exact selector.
