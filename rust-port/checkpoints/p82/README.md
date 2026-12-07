# P82 backend and MCP behavior

See the [coverage table and action ledger](P82-COVERAGE.md) for bounded
Linux evidence and which released action families remain unverified.

| Workflow | Linked acceptance check | Scope |
| --- | --- | --- |
| TypeScript Related follows an explicitly typed function with a lower camelCase name to its value import. | [Function and importer navigation](accept-typescript-camel-function-related.mjs) | Exact sibling locations only; preserves explicit types, bounds, grants and unrelated declarations. |
| Rust Trace includes direct call positions in a simple while condition and body. | [Loop caller locations](accept-while-callers-trace.mjs) | Reports written positions once; no predicate evaluation, iteration, provider, or new access. |
| One MCP connection uses grouped Search results to locate a Rust definition and read both exact ranges. | [Search, Definition, and Read in one session](accept-search-definition-read-one-session.mjs) | Verification only: same exact single-file Rust grant throughout. An ungranted sibling remains denied. |
| Tree and Inspect preserve released ASCII display order with labels such as `@scope` and `C#`. | [Resource display order](accept-navigation-ascii-labels.py) | Sorts only labels already admitted by existing policy; Unicode fallback and access are unchanged. |
| Blank lines between ordinary stdio requests no longer trigger unwanted errors or disrupt reply matching. | [Stdio separators](accept-stdio-separated-requests.py) | Existing UTF-8 JSON framing, genuine malformed-frame errors, limits and Work behavior remain unchanged. |
