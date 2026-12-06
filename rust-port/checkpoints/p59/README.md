# P59 backend and MCP behavior

P59 improves three existing exact-grant workflows and adds four linked
regression checks. It does not add a callable action or change authority.

| Change | Acceptance check | Scope |
| --- | --- | --- |
| TypeScript Impact recognizes static star and namespace star re-exports. | [TypeScript re-exports](accept-typescript-star-reexports.mjs) | First-line, complete literal edge between the same granted sibling `.ts` files. No symbol enumeration, code, resolver, or HTTP scope. |
| Rust marker Implementation accepts a struct with two distinct private primitive fields. | [Two-field marker](accept-pair-marker.mjs) | One exact file and one explicitly anchored trait implementation. The field names/types and source are not returned. |
| Inferred grouped context Search can use literal horizontal tabs. | [Inferred tabs](accept-inferred-tab-context.mjs) | Exactly two existing ordinary grants or one exact label selected within that pair. Case-sensitive fixed pattern and existing bytes/windows only. Automatic, single-file inferred, and connector cases do not gain it. |
| A same-session Read refreshes receipts after an equal-size replacement of one granted file. | [Replacement continuation](accept-replaced-granted-read.mjs) | Changed and unchanged windows show the correct fresh file digest. Same sibling, reversed order and mixed-grant denial were checked. Verification only. |
| Capped HTTP Snapshot still provides known manifest labels for exact follow-up Read and Search. | [Capped manifest continuation](http-capped-manifest-workflow.mjs) | Both generated exact root manifests remain visible as metadata with a one-file inventory limit. One chosen manifest feeds exact reads and a literal search. Verification only. |
| Changes `tidy_plan` is not a file grant or an exact Git diff action. | [Normal boundary](tidy-plan-boundary.py) and [one-file owner boundary](owner-tidy-boundary.py) | Ordinary stdio and authenticated localhost refuse the call. A separately admitted one-file diff still advertises only diff. Verification only. |

The [Tidy Plan dependency audit](TIDY-PLAN-BOUNDARY.md) explains why the
released READ annotation does not imply that planning is side-effect-free.
The real stock planner writes a private expiring plan and journal when
it has an authorized baseline; we only verify its missing-baseline failure.
See the [coverage ledger](P59-COVERAGE.md) for the linked Rust result.
