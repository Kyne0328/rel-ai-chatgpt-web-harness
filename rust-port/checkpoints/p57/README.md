# P57 backend and MCP behavior

P57 advances the private Process List component and improves four
existing exact-grant workflows. It does not add a callable MCP action
or new file authority.

| Change | Acceptance check | Scope |
| --- | --- | --- |
| TypeScript Impact recognizes complete static default and namespace imports. | [TypeScript import forms](accept-typescript-import-forms.mjs) | The exact pregranted `.ts` sibling pair only; no export binding, namespace enumeration, type-only imports, provider, or execution. |
| Rust Implementation chooses the marker implementation at the specified anchor when two are present. | [Anchored marker pair](accept-anchored-marker-pair.mjs) | One exact granted file with two distinct declared unit structs and two matching empty impls. Reports only the anchored impl, not source or inferred relations. |
| Ordinary two-file grouped Search infers context when a request supplies context options but omits mode. | [Inferred context](accept-inferred-context-pair.mjs) | Uses the existing explicit case-sensitive context path and budgets; both exact grants or one exact label only. No HTTP inference, inferred prefix, or additional authority. |
| Ordinary exact-pair Read accepts a valid carried-over directory entry limit. | [Inert directory limit](accept-inert-directory-limit-on-file-pair.mjs) | The value is validated and does not limit file receipts. No change to directory, connector, larger, or mixed-grant behavior. |
| The complete HTTP Snapshot → Search → Read workflow was verified at the 4 KiB label-array boundary. | [Snapshot omission continuation](http-snapshot-wire-omission-workflow.mjs) | Once displayed labels are capped, Search can find an already-granted omitted label, not an ungranted sibling. Read consumes the exact selected path and line. No product change for this check. |

The private [process lifecycle fold](PROCESS-LIST-LIFECYCLE.md) validates a
complete, already-authorized history and produces an immutable input for the
P56 roster projection. The code cannot obtain that history on its own.

The [coverage ledger](P57-COVERAGE.md) distinguishes the verified service
behavior from these separate component tests and from full release parity.
