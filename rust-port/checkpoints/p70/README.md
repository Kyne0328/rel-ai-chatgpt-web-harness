# P70 backend and MCP behavior

The [coverage table and action ledger](P70-COVERAGE.md) distinguish
verified Linux cases from unresolved release parity. File grants do not change.

| Change | Acceptance check | Scope |
| --- | --- | --- |
| A capped one-file Read accepts a matching window whose start defaults to line one. | [Capped prefix default echo](accept-capped-prefix-default-echo.mjs) | Same grant and effective window, with no added range or budget. |
| Profile and Inspect recognize the literal root file named `.csproj`. | [Literal project profile](accept-literal-csproj-profile.py) | Existing exact grant and name metadata only. Arbitrary project suffixes and nested lookalikes are not expanded. |
| Rust References works alongside a single unrelated literal constant. | [Const companion References](accept-const-companion-references.mjs) | Exact granted file, locations and counts only; constant names and values are not returned. |
| Case-folded grouped Search infers context when an explicit option and one exact granted label are supplied. | [Inferred folded exact context](accept-inferred-folded-exact-context.mjs) | Two existing grants, exact selected label, unchanged ASCII and context limits. Slashes and wildcard filters do not gain inferred support. |
| TypeScript Related locates a named import split across three lines. | [TypeScript multiline importer](accept-typescript-multiline-import-related.mjs) | The typed export is still first line in the exact granted sibling; file and line metadata only. |
| A literal UTF-8 BOM stays significant when passed from an exact HTTP Read into Search. | [BOM literal round trip](http-bom-literal-search-roundtrip.mjs) | Verification only. Exact UTF-8/CRLF bytes and digests are preserved, and ungranted peers remain excluded. |

The [retained compact Read comparison](accept-retained-large-compact.mjs)
reruns the exact old prefix-echo request against tagged stock and the
same Linux candidate. Its other Read limits and refusal controls remain.
