# Managed Process List: the missing Rust dependency

**No new MCP binding in this batch.** Rust P54 does not have an authoritative,
caller-scoped managed-process roster. Returning an empty success would say
there are no managed processes when the service cannot answer that question.

## What stock actually lists

The [v1.3.0 binding][stock-binding] calls [the managed-process service][stock-handler].
[List][stock-list] filters real managed records by the independently confirmed
caller and workspace. It defaults to active records, includes an orphaned
record in that view without implying it is currently responsive, and can
include recent terminal records, sort them, and limit results. An explicit
terminal status makes those records eligible. Its [permission check][stock-access]
does not require the original task for listing, but still enforces principal and
workspace boundaries. The [connector projection][stock-connector] is narrower
than the full [stock record shape][stock-record].

The current stock List entry hydrates and prunes the manager before filtering.
Those routines can read retained state, reconcile prior runtime records and
remove expired terminal data ([hydrate][stock-hydrate], [reconcile][stock-reconcile],
[prune][stock-prune]). Reusing that entry from Rust is not an observational
read-only adapter.

## Why this is not a simple route addition

- [Rust release dispatch][rust-dispatch] admits only the scoped file and
  inspection tools. A file grant does not establish a managed-process principal
  or authority.
- The [dashboard contract][rust-dashboard] explicitly reports process roster
  unavailable. Its empty arrays are shape placeholders, not observed data.
- The [Rust one-shot runtime][rust-process] owns a bounded cleanup/reaping slot
  for trusted internal programs. It has neither stable managed IDs nor a
  persistent principal/workspace map. For example, the [Git version receipt][rust-git]
  invokes a fixed command and discards the child when complete. A private
  worker handle, a PID, or a historical dashboard row is not inventory data.

Rust links below use the P53 commit because all four referenced files are
byte-for-byte unchanged at P54. Scope reviewed: ordinary Linux Rust service,
not the legacy JavaScript app or an OS-wide process listing.

## Smallest useful next engineering task

**Build and prove an owner-scoped inventory projection before exposing a tool.**
Keep it pure and detached until an authoritative owner exists:

1. Define an immutable snapshot typed as `Unavailable` or an owner-attested,
   fixed-revision set of redacted records. Distinguish verified empty, stale,
   unavailable, and state whose exit is unknown. No PID discovery or read of
   unsupplied files. Do not treat a metadata path, tool argument, or shared
   file grant as authority.
2. Define the producer separately: the lifecycle owner must be the source of
   both record attribution and confirmed transitions. Any future access must
   be authorized for the owning principal and workspace independently; if a
   producer or proven binding is missing, do not list the action. New
   ownership or transport work is a separate change, not part of this audit.
3. Project already admitted rows only. Reuse stock filter/order/limit behavior
   for those rows and keep stock ordinary versus connector field comparisons
   separate. Keep retention, OS inspection, lifecycle mutation, job controls,
   and log or command retrieval out of this first projection.
4. Verify a pure projection with synthetic signed-off input fixtures: valid
   known-empty inventory, producer unavailable/stale, distinct workspaces and
   owners, active/terminal/orphaned filtering and ordering, result limits, and
   redaction. Independently demonstrate that an isolated test attachment for
   one admitted principal can use the real MCP entry point and that another
   principal cannot infer any of those rows. Only after the owner path is
   proven does a passing MCP request establish bounded List coverage.

## Stock evidence reproduced

The [isolated stock fixture](stock-terminal-list.mjs) uses four generated,
recent **terminal** records with no PIDs or real workspace directories.
It imports the tagged function directly, not the MCP tool. Seven checks
passed: default active gives zero; the right owner and workspace give
two terminal rows in order; limit 1 preserves the newest; explicit stopped
status filters; a foreign principal sees none; mismatched and missing
connector workspace requests have distinct errors. Input metadata bytes were
unchanged. The Node permission sandbox does not permit child processes,
network, or addons. It is not evidence of the active or restored-running
branches, Rust end-to-end behavior, or full protocol parity.

Reproduce with:

```sh
bash verify-stock-terminal-list.sh /path/to/tag-checkout /path/to/prepared-tag /path/to/node-v26.8.2
```

The runner requires the exact v1.3.0 revision and checks the central stock
inputs against that tag before hermetic fixture execution.

[stock-binding]: https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/d3fe775b8f61d858c6e205fba970bc4a21f43376/src/tools/actionRegistry.js#L151
[stock-handler]: https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/d3fe775b8f61d858c6e205fba970bc4a21f43376/src/tools/handlers.js#L239-L245
[stock-list]: https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/d3fe775b8f61d858c6e205fba970bc4a21f43376/src/processManager.ts#L1298-L1327
[stock-access]: https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/d3fe775b8f61d858c6e205fba970bc4a21f43376/src/processManager.ts#L1582-L1636
[stock-connector]: https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/d3fe775b8f61d858c6e205fba970bc4a21f43376/src/tools/connector.js#L273-L278
[stock-record]: https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/d3fe775b8f61d858c6e205fba970bc4a21f43376/src/contracts/processes.ts#L21-L72
[stock-hydrate]: https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/d3fe775b8f61d858c6e205fba970bc4a21f43376/src/processManager.ts#L2659-L2675
[stock-reconcile]: https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/d3fe775b8f61d858c6e205fba970bc4a21f43376/src/processManager.ts#L2422-L2458
[stock-prune]: https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/d3fe775b8f61d858c6e205fba970bc4a21f43376/src/processManager.ts#L2893-L2915
[rust-dispatch]: https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/6eeb83723f99ecf9e0ec4016432e34f88cd23bc4/rust-port/backend/stage/app-service/src/mcp.rs#L363-L427
[rust-dashboard]: https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/6eeb83723f99ecf9e0ec4016432e34f88cd23bc4/rust-port/backend/stage/app-service/src/release_dashboard/overview.rs#L625-L634
[rust-process]: https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/6eeb83723f99ecf9e0ec4016432e34f88cd23bc4/rust-port/backend/stage/app-service/src/process_runtime.rs#L1-L52
[rust-git]: https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/6eeb83723f99ecf9e0ec4016432e34f88cd23bc4/rust-port/backend/stage/app-service/src/release_dashboard/diagnostics_git_version.rs#L1-L37
