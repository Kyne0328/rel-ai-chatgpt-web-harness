# Process List still needs an authoritative lifecycle owner

**Do not publish the action or return a dummy empty roster.** In the audited
P57 tree `0c91fe626f030d7b4dd18897a5c856e0b51edb39`, the
[projection and fold](../../backend/stage/app-service/src/lib.rs#L127-L140)
are privately compiled with no non-test runtime caller. That is working
component code, not a working process manager.

- The [dashboard read model](../../backend/stage/app-service/src/release_dashboard/overview.rs#L625-L634)
  explicitly says no verified process roster is connected. Its empty arrays
  are placeholders, not evidence of zero jobs.
- The [one-shot runtime](../../backend/stage/app-service/src/process_runtime.rs#L1-L52)
  tracks a bounded cleanup slot for fixed trusted subprocesses. It does not
  produce persistent IDs, complete observations, or owner/workspace identity.
- The [service startup peers](../../backend/stage/app-service/src/bin/relai-service.rs#L235-L246)
  are narrowly for folder picking, storage and analytics. The
  [ordinary MCP setup](../../backend/stage/app-service/src/bin/relai-service.rs#L347-L357)
  admits a file grant and local bearer, not process inventory. A dashboard
  cookie, file path, task ID or client-provided claim cannot fill that gap.

## The smallest integration worth counting

1. **Capture evidence at its source.** In a genuine, explicitly authorized
   persistent-job owner, maintain one private, serialized registry for the jobs
   it actually owns. The manager, not jobs or the MCP client, records opaque ID
   allocation and observed phase changes. At the same consistency point,
   provide the complete redacted change prefix and the authoritative generation,
   revision and bounded validity deadline. Confirmed terminal state may come
   only from that same owner; missing evidence stays unresolved. Do not
   backfill from host PIDs, diagnostic subprocesses or release-shaped arrays.
2. **Bind admission independently.** An authorized owner attachment must
   establish the current principal and canonical workspace independently of
   the batch and of the request arguments. Return only that scope and only the
   redacted projection, with the [P57 fold](../p57/PROCESS-LIST-LIFECYCLE.md)
   validating the matching fence and the [P56 selector](../p56/PROCESS-LIST-PROJECTION.md)
   applying the filters. Producer disconnect, incomplete evidence, capacity
   overflow, unknown restart recovery, or stale generation stays unavailable.
   A fresh empty in-memory map is not proof of an empty existing scope.
3. **Prove delivery through the real boundary before listing the binding.**
   In a separately authorized isolated lifecycle fixture, drive the real
   producer for one owner and workspace, then verify both a nonempty projection
   and a verified complete-empty view at the actual proposed entry point.
   Verify default active vs retained terminal ordering, limits, no leakage to
   a second owner or workspace, expiry/disconnect, and no results on an
   unproven restart/generation transition. Then verify stock wire fields
   in the intended transport. Until this works, keep ordinary stdio and HTTP
   unadvertised and refusing the request; no new binding is counted.

This task does not change producer, permissions, process behavior, or
advertisement. It supplies the [negative boundary regression](process-list-boundary.py):
two authentic Linux transports, four Process List refusals with no success
or dummy count, four unchanged catalog reads, and two positive exact-file
Read controls. It runs only the pinned service on disposable local fixtures,
binds only to localhost, checks the normal answer's content and digest, verifies
fixture preservation and clean EOF, and does not start any managed job.

```sh
python3 -B process-list-boundary.py /path/to/relai-service PINNED_SHA256 /path/to/matched/public
```
