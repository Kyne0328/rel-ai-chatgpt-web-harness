# Opt-in closed failed-activity attachment: integration contract

Proposal only. The existing mock reader and replay are unchanged. The
normal service, startup parser, config, desktop and Cargo currently have
no attachment registration.

## Useful released behavior

The 1.3.0 Troubleshooting view calls
`GET /api/diagnostics[?workspace=alias]` and renders
`report.logs.failedActivity`. The released filter reads the action label,
summary, and optional workspace; the row reads `ts`, `tool`, and
`message || error`. An event ID is optional for the React key and is not
a user interaction requirement. A chronological list of safe dates,
allowlisted actions and fixed failure categories will still populate the
real renderer, its action/severity filtering, and its visible row count.
Raw error searches, activity/session IDs, source messages and links to
individual events are not necessary for this subset and are not supported.

Keep the existing release report envelope. The only new report content is
the safe existing failed-activity rows and one visible scope note:
`Approved closed capture only`. Keep the local project and connection
findings from the ordinary Rust report and update summary/report text
consistently. Leave service logs, resources, live requests and native
checks unavailable. The copyable report can list only the same static
summaries, dates and allowed tool/error categories. Neither API nor proof
calls the released copy, download or support-export actions.

The frozen Rust projector emits precisely `{ts,tool,errorCode,error,result}`.
The timestamp is canonical UTC or null. There are 17 allowed tool labels
including the generic fallback, and 12 fixed code/message pairs including
the generic fallback. Enumeration of these constants gives at most
171 UTF-8 bytes per minified row and 3,441 per 20-row JSON array, including
commas and brackets. Fixed safe text lines for that same set need under
2.5 KiB. The visible count is not the number of failures across all
history, current activity or machine health.

## Independent startup authorization

One optional trusted launcher operand, accepted once in normal local HTTP
mode and never by stdio, configuration, a Dashboard write, an environment
variable or another dashboard request:

```text
--closed-audit-fixture <absolute canonical test scratch> <captured child leaf>
                       <single opted fixture alias> <primary SHA256>
                       <rotation SHA256 or literal absent>
```

The token list above is one fixed startup option, not a shell command or
new inbound API. The root follows the frozen mock shape: an owner-minted
`.relai-failed-audit-test-*` scratch and its direct
`relai-release-failed-audit-*` child, both exact mode 0700. Both source
names are fixed: `audit.jsonl` and optional `audit.jsonl.1`. Use exactly
64 lowercase hex characters in receipts. The single scope is one of the
frozen synthetic scopes `project-a`, `project-b`, `project-empty` and
must also be in the explicitly loaded normal workspace config. Do not
accept all-workspaces authorization, a raw audit path, fallback profile
selection, an unbound receipt, or any scope inferred from an MCP bearer.
`--closed-state-dir` does not itself authorize any audit attachment.

The caller obtains the two receipts only after the approved producer
flush and capture; the reader never manufactures a receipt from whatever
file happens to be present, resets it, or treats a checksum as proof that
a live log has closed. A digest authenticates bytes against the expected
pin, not who produced them or whether they are synthetic. The trusted
owner launcher must select the previously approved disposable producer
receipt independently of the normal settings and Dashboard session.
No new producer is started automatically.

Initialize the attachment with canonical same-owner directory/slot
identity stamps, by no-follow descriptor metadata only. Do not read
audit file bodies on initialization. An invalid explicit option is a
startup usage error; a valid option whose independent copy is missing,
unreadable, ambiguous or stale keeps ordinary service access but is
unavailable for the chosen scope. A file appearing later does not
authorize it. Never reopen it as a new capture or silently renew the
receipt.

## Serving and freshness

The normal route must pass its current loopback Host/origin/method and
Dashboard-cookie checks first and use the existing Diagnostics scope
validation. Then compare the resolved scope with the exact approved
fixture alias. Only the exact selected response can invoke the read.
Bare `/api/diagnostics`, a different alias, invalid filters, bootstrap
requests and MCP bearers must not inspect this capture. With no launch
option, even supplying that fixture alias keeps the existing metadata-only
route. No background read, SSE event, provider look-up or retry is added.

For the exact selected view, ensure the startup directory/slot identity
is unchanged before and after using the frozen fixture reader. Bind each
opened descriptor to the validated scope and reject file identity changes,
symlinks, hardlinks, odd modes, wrong directory/capture, changed or
missing hashes, unexpected rotation, partial/malformed data and size
violations. Retain the old provenance on failure; do not accept an atomic
replacement even if its bytes have the same digest. “Stale” means the
receipt/identity is no longer valid, not that a historical event is old.

- Successful capture: HTTP 200 with the original report shape, safe
  scoped rows and a visible scope note. A verified empty window is
  allowed here and only here, as an empty **closed snapshot**.
- Expected capture unavailable: HTTP 503 with the released
  `diagnostics_unavailable` error shape and a fixed no-evidence message.
  Do not give the explicitly selected view HTTP 200 with empty rows.
  The original renderer unconditionally prints “0 shown” for a successful
  empty failed-activity array. With a failed refresh it instead marks any
  retained view as an earlier snapshot and offers retry.
- No authorized selected capture: normal metadata-only behavior, with its
  existing partial-evidence warning and without consulting any source.

A future adapter can take the launcher-bound capability and enrich the
already validated Diagnostics response. It should call the frozen
reader, not add a second audit parser or create a separate API. There is
no requirement to add connection or task state hooks.

## End-to-end gate before wiring

1. Re-run the frozen mock replay from a source-only restore. Use the
   pinned writer/flush and compare with the existing release audit
   readers, report builder and renderer. Create independent owned
   captures for failure rows and a verified empty selected scope.
2. Start the actual candidate service with each capture separately,
   exact producer receipts and disposable explicit config. With the
   ordinary Dashboard cookie, read the selected existing route, compare
   scalar counts/dates/categories to the mock replay, and ensure the
   released filter shows and filters these rows without source IDs or
   raw text. Show the closed-capture note for the known zero.
3. Check that unconfigured, wrong scope, no opt-in, all-workspace,
   duplicate/path-like query, expired/missing cookie, bootstrap and MCP
   bearer do not access the attachment or surface its data. Verify no
   live/default profile read when a separate decoy profile contains
   attractive audit/runtime data.
4. After app startup, separately undo one authoritative fixture fact
   (primary or rotation tamper, original file remove, same-byte inode
   replacement, or permissions/links). The exact selected response
   must now be a generic unavailable 503, not rows or verified zero.
   In the original renderer, a failed refresh must mark any previous
   rows as an earlier snapshot. No automatic reseal, fallback, retry or
   recovery may occur.
5. Verify the authorized capture and all decoys byte-for-byte and that no
   file appears. Check open routes and managed shutdown stay unchanged.
   No profile, provider, network destination, export or telemetry is
   involved in the test.
