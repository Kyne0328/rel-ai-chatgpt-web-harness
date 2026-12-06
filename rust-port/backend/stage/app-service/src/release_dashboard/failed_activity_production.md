# Closed failed activity: production boundary and remaining proof

Design only. The three-name fixture adapter and its isolated real-Diagnostics
base replay remain frozen. Nothing below is registered in normal startup,
routing, settings, or Cargo.

## Why the fixture is not a production option

In the 1.3.0 release, `core/diagnostics.ts:getDiagnosticsReport` reads
`readAudit(config, {limit: 200, workspace})`. `audit.js:readAudit` uses the
current configured audit location, a rotated file for a selected workspace,
and the writer's in-memory in-flight and pending rows. The native report
export in `electron/diagnostic-files.js:exportReport` writes the already
built diagnostic report. It is not a closed audit capture or a producer
receipt. The closed History database capability likewise authorizes no audit
source.

The fixture is a verified historical subset, not an implementation of that
live read. Its `FixtureScope` contains three literal synthetic aliases and
its directory conventions belong to tests. There is no registered trusted
closed audit capture and approval workflow today. Hashes prove expected
bytes, not who closed the capture, that the source is outside the current
profile, or which scope the owner approved. A normal CLI must not accept
synthetic fixture names or arbitrary path-and-hash arguments as a substitute
for that authority.

## Narrow real opt-in without expanding filesystem authority

A trusted, separately approved capture owner would pass one
`ApprovedClosedActivity` capability to normal startup. It is explicitly
for **one** exact configured workspace on that service, not permission
to read workspace files, any audit path or another project's rows.

1. Bind the approval to the current authorized, normalized configuration
   and one alias by exact case-sensitive key membership, with the same
   bounded safe alias syntax as the existing Diagnostics route. The
   capability is minted after this check, not from an audit row, request,
   URL, environment override, bearer, or saved settings toggle.
2. The independent producer must already possess the approved closed
   **copy**. Its ownership and closure proof is separate from normal
   startup, from what the logs say, and from any live/default profile.
   Pin the primary and expected rotation presence/content, validate
   no-follow identity, bounds and read-before/read-after consistency.
   The producer reads only those independently approved fixed slots.
   There is no current log/profile discovery, rescan, fallback or recovery.
3. Keep arbitrary alias work to one internal equality predicate after
   the existing release deduplication and before the existing retained
   row window. A private validated selected-scope type can replace the
   three-name fixture enum in the **future production core** without
   expanding source authority. Keep the mock source and receipts frozen.
   Do not remap source aliases to a fixture name, duplicate unchecked
   log parsing in the router, or expose a public "all workspaces" path.
4. Prefer handing off only a bounded immutable, already-projected safe
   payload over a single-use private descriptor. The serving process has
   **no raw audit read authority**. The handoff contains a format version,
   exact startup-bound selected alias, capture receipt/provenance and
   at most 20 rows. For a Linux implementation, a launcher-supplied
   write/grow/shrink-sealed descriptor would avoid arbitrary input paths.
   A receipt or stored export by itself is not sufficient authorization.
   If ongoing source identity checks are required, they must be against
   the already approved closed copy capability only, never original
   running logs. No receipt may be renewed automatically.
5. Validate provenance and consume the capability once. Associate it
   only with the normal, already cookie-authorized
   `GET /api/diagnostics?workspace=<exact alias>`. No launch capability,
   an unselected report, or a different alias retains the existing
   metadata-only/partial-evidence report and never inspects a source.
   A valid selected receipt with zero retained failures may say so, as
   a bounded closed snapshot. A selected attachment that is unavailable,
   stale, or revoked returns the released 503 `diagnostics_unavailable`
   shape, not a successful empty list. That is necessary because the
   original renderer prints "0 shown" for a successful empty list.
   No server-side watcher, SSE event, receipt renewal, or file write.

The renderer keeps its existing action filtering and visible count with
the already-proved safe `{ts,tool,errorCode,error,result}` record.
`error` comes from the fixed category table; `ts` is canonical UTC or
null. The valid maximum remains 171 JSON bytes per row and 3,441 per
20-row array. The view identifies a bounded closed snapshot, never live
activity. It gains no text search of original errors, source paths, IDs,
workspace labels from the captured rows, or links to individual events.
None of those raw fields is required for the narrow failure list.

## Required proof and stop condition

Before any production route registration, prove that an owner-approved
closure receipt can exist without normal runtime reading a user's
current or default logs. Then test an ordinary configured alias such as
`Client-App_42` and a differently cased sibling with synthetic data only.
The same closed bytes must give the pinned released order, count and
safe row projection for just the independently approved exact alias.
Prove absence/wrong scope/bearer/anonymous requests cannot touch the
attachment, same-byte replacement or receipt invalidation cannot widen or
re-arm it, and selected stale is 503. Verify literal source canaries and
file bytes remain protected, and assert no default log/profile opens.

If the available launcher cannot provide a real independently approved
closed producer receipt, or the only way to supply it is live profile
discovery, leave the attachment unregistered. The already-verified
metadata-only Diagnostics route is the truthful normal result. Do not
ship a fixture-only CLI as the released feature.
