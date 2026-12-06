# P66 backend and MCP behavior

The [coverage table and action ledger](P66-COVERAGE.md) distinguish
verified Linux cases from unresolved release parity. File grants do not change.

| Change | Acceptance check | Scope |
| --- | --- | --- |
| A continuation on a sole granted file tolerates a leftover directory-entry limit. | [Inert limit on a sole file](accept-inert-limit-on-sole-file.mjs) | The limit does not change the lines returned or grant directory access. |
| Rust Implementation locates a marker implementation for a closed enum with one to four unit variants. | [Enum marker](accept-enum-marker.mjs) | Same granted file, structural location only; no variant names or code are returned. |
| Workspace Profile and Inspect recognize `bun.lockb` and `gradlew` when either is the only granted root file. | [Bun and Gradle Profile](accept-bun-gradle-profile.py) | Reports the fixed name only. No binary content is read and no wrapper is run. |
| TypeScript Impact recognizes one default binding plus a namespace alias from the exact granted sibling. | [Default plus namespace import](accept-typescript-default-and-namespace-imports.mjs) | Returns a static file edge, not binding names or source text. |
| Exact HTTP Read recovers whole lines after compact Search clips a preview. | [UTF-16 Search preview round trip](http-search-preview-utf16-roundtrip.mjs) | Verification only. Rust avoids splitting an emoji even where the tagged preview does; the exact Read bytes and full digests agree. |
| Compact single-pattern Search accepts a literal folder filter that selects one of two granted labels. | [Compact folder Search](accept-compact-folder-scalar.mjs) | Local only; exact result paths and lines can feed a subsequent Read. No new labels are discovered. |
