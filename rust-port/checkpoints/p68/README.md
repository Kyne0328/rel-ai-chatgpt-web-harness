# P68 backend and MCP behavior

The [coverage table and action ledger](P68-COVERAGE.md) distinguish
verified Linux cases from unresolved release parity. File grants do not change.

| Change | Acceptance check | Scope |
| --- | --- | --- |
| A granted file that is renamed does not carry its grant to the new name. | [Read after rename and restore](accept-rename-read-recovery.mjs) | Verification only. Read returns the still-granted sibling while the selected label is missing, and recovers the original bytes after restoration. |
| Local case-insensitive compact Search matches nonblank tab-delimited literals. | [Compact folded tab](accept-compact-folded-tab.mjs) | Two existing portable grants and the same bounded ASCII reader. Tabs remain literal, not arbitrary whitespace. |
| Rust Definition works alongside one unrelated plain scalar constant. | [Const companion Definition](accept-const-companion-definition.mjs) | Same granted file and exact function anchor. No constant value or source is returned. |
| JavaScript Related locates an exact named import split across three lines. | [Multiline named import](probe-multiline-related.mjs) | The matching export is still a first-line declaration in the other already-granted file. Returns file and line positions, not source or resolved code. |
| Visually identical Unicode paths stay distinct in HTTP Read and local artifact retrieval. | [Unicode label artifacts](http-stdio-unicode-label-artifacts.mjs) | Verification only. Two separately granted paths preserve distinct byte digests under reverse redemption order. |
| Two granted files with the same basename retain separate local artifact links. | [Same-basename artifacts](accept-same-basename-artifact.py) | Verification only. Exact full-path grants and private links; bare basename and ungranted lookalikes are refused. |
