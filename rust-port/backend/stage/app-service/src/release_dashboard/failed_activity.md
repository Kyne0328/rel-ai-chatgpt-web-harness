# Mock-only closed failed-activity projection

This verifies the existing Rel.AI 1.3.0 Troubleshooting **Failed activity**
read contract on a disposable synthetic audit capture. It does not register
a route or module in the normal service, inspect a current profile, or
implement an audit writer, recovery, export, or telemetry.

The caller supplies an explicit mock producer receipt for a freshly minted
capture under the test scratch root. The receipt binds the SHA-256 of
`audit.jsonl` and the exact absence or SHA-256 of `audit.jsonl.1`. The reader
opens only those names relative to directory descriptors, without following
links. The scratch and capture directories are canonical, owned and mode
0700; each artifact is a single-link owned mode-0600 regular file. Both fixed
slots are capped at 256 KiB, their identities and hashes are checked, and
the directory and file identities are checked again before returning
evidence. This does not infer capture completeness from a location or the
lack of writers. The producer must explicitly close and capture the evidence.

For the all-workspaces fixture scope, the release uses the primary file
only. A selected known fixture project uses rotation then primary, keeps
the first retained audit occurrence with a given audit identity, then
filters the exact project. The released reader takes the final 200 audit
rows before selecting failures. The released report classifies
`ok === false` or a truthy error as failed; it does not count a tool with
`ok: true` just because an independent command outcome failed. It orders
failures chronologically and returns at most 20. This proof supports
canonical UTC timestamps and bounded ASCII lowercase/numeric source ties;
unrecognized dates are not displayed. Unauthorized, changed, malformed,
partial, missing or oversized evidence reports `available: false`,
`count: null`, no rows. An authorized empty capture instead reports count
zero. Any alternate date format, larger release log, unknown scope, or row
above fixture limits is not represented as current live evidence.

The output exposes only the visible count, canonical timestamp or null,
allowlisted action and error category, fixed failure text, and a fixed
failed result. It never serializes input messages, metadata, paths,
credentials, workspaces or audit/task/event identities. Unknown actions
and categories use a generic label, not the source string. The visible
count is not a historical total or a health clearance.

## Reproduce

From `rust-port` with the pinned Node/Rust tools and cached rust-port
dependency artifacts:

```sh
node replay-release-failed-activity.mjs
```

The fixture stage uses the exact released audit writer and its flush,
captures the named disposable files, and compares four scoped Rust
results with released `readAudit`, `buildDiagnosticReport` and the
existing renderer's filter functions. It also checks the first-ID rule,
now-unavailable conditions, unscoped rotation exclusion, released
windowing, output allowlisting and no fixture mutation. The script links
only a tiny temporary harness directly against cached `serde_json`,
`sha2`, and `libc`; it does not build, replace or link the normal
service. All temporary data is removed on exit. Use
`RELAI_AUDIT_TEST_SCRATCH` to override its enclosing scratch location and
`RELAI_AUDIT_TEST_DEPS` for an existing alternate dependency cache.
