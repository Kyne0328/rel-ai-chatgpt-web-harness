# Standalone Activity vs. selected task activity

Reference: pinned Rel.AI MCP 1.3.0 commit
`d3fe775b8f61d858c6e205fba970bc4a21f43376`.

**No released selected-task standalone GET.** In
`src/ui/features/sessions/react.js`, “View all activity” and the event row
link add `workspace`, `task`, `time=all`, and optionally `event` to the
Activity hash route. These are browser filters, not server scope. The
released Activity view gets `/api/logs?limit=500` and sends only `limit`
and `cursor` for older pages. It applies the task/workspace filter to
already-loaded rows, and its inspector finds the requested event in that
loaded set. The normal authenticated logs handler in `src/http/dashboard.ts`
also only parses `limit` and `cursor`.

`src/core/dashboard-runtime.ts::dashboardLogs` has no task/workspace
predicate. It reads indexed history globally and, for the initial page,
merges the current local audit tail. It returns a top-level
`{ok, entries, page: {hasMore, nextCursor}}` plus available audit metadata;
the cursor advances over the global indexed scan, not the visible filtered
rows. `mergeDashboardActivity` also normalizes, deduplicates and orders its
inputs. Substituting one closed task or its continuation at this endpoint
would misstate the source and completeness. The tested Rust normal route
currently returns 501, not a fabricated empty history.

**Keep the existing scoped workflow.** Tasks → select a retained task →
Recent activity → View more activity uses
`/api/tasks/session?task=…&activityOnly=1&activityLimit=…&activityCursor=…`.
Its nested `activity.entries` and `activity.page` are the exact retained
selected scope exposed by the authorized copied snapshot; the cursor is
meaningful only for that selection/capture. The standalone parser rejects
this nested response. The unmodified paired replay
`rust-port/replay-release-retained-session-activity.mjs` verifies labels
and selected cursor values through the authenticated normal Rust route.
Do not claim that this makes standalone Activity available.

**Anchor caveat.** The paired selected replay compares like-for-like
loaded selected pages: the original event bookmark hash can differ when
a structured tool object has the same values in a different key order.
However, a local pure check using the released Activity entry constructor
and `mergeDashboardActivity` confirmed that for those two authored rows
the release's standalone normalization adds `id=eventId` and flattens
`tool`. The original selector hashes those normalized rows differently
from the original selected-task links even before the Rust port. A
History-only ordered serializer for existing sanitized fields could address
the narrower selected-wire drift later, but not this standalone mismatch.
No cross-task read, column/payload expansion, log adapter or route is proposed.
