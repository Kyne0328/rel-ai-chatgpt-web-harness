# P69 backend and MCP behavior

The [coverage table and action ledger](P69-COVERAGE.md) distinguish
verified Linux cases from unresolved release parity. File grants do not change.

| Change | Acceptance check | Scope |
| --- | --- | --- |
| A saved directory limit stays inert when reusing the exact line bounds from a large Read. | [Capped Read follow-up](accept-capped-followup-with-saved-limit.mjs) | Verification only. Existing file, range and byte limits stay in force. |
| Folded grouped Search matches literal tabs in a strict folder filter. | [Folded folder tab](accept-folded-folder-tab.mjs) | Only a filter selecting one of two existing grants, with the same ASCII and size limits. |
| Rust Hover works alongside one unrelated literal constant. | [Const companion Hover](accept-const-companion-hover.mjs) | Same-file structural metadata; the constant value and function body are not returned. |
| JavaScript Related recognizes a bounded multiline function export header. | [Multiline Related](probe-multiline-related.mjs) | Exact named import in the already-granted sibling; locations only, no source or evaluation. |
| Uppercase `.CSV` and `.JSON` artifacts preserve names, MIME types and exact bytes. | [Artifact data MIME](accept-artifact-data-mime.py) | Verification only. Unauthorized filename lookalikes stay refused. |
| Canonically equivalent literal strings stay distinct through authenticated Read and Search. | [Canonical literal Search](http-read-canonical-literal-search.mjs) | Verification only. Exact-file selectors exclude same-literal peers from the response. |
