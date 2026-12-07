# P84 backend and MCP behavior

See the [coverage table and action ledger](P84-COVERAGE.md) for bounded
Linux evidence and which released action families remain unverified.

| Workflow | Linked acceptance check | Scope |
| --- | --- | --- |
| After a JSON typo, a corrected Read works on the same authorized loopback connection. | [Loopback parse recovery](http-syntax-typo-recovery.mjs) | Verification only. Tag and Rust match status, error code, and exact read receipts; message punctuation differs. |
| Eight granted document links remain independently readable after reaching the Rust link limit. | [Document review budget](accept-resource-bundle-budget.py) | Verification only. The ninth document is still readable inline; the tag allows a ninth link. Lists never include issued links. |
| JavaScript Related links a named default export, including a client component, to its same-name default import. | [Default function navigation](accept-javascript-default-function-related.mjs) | Exact sibling positions only. No body, alias inference, or runtime resolution. |
| Architecture ties use the released English display order before applying the requested result limit. | [Architecture display order](accept-architecture-display-order.mjs) | Uses only existing eligible names and scores; no new file access or verified runtime entry point. |
| Read points to the invalid guidance option before starting the read, then accepts a corrected request. | [Read option validation](accept-read-guidance-mode-validation.mjs) | Only ordinary already-granted requests. No accepted values, file access, resource path, or HTTP behavior changes. |
