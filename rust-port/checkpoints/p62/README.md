# P62 backend and MCP behavior

The [coverage and action ledger](P62-COVERAGE.md) separates scoped
positive results from items that still have no current proof. For
a standalone Linux verification without a real profile, use the
[backend smoke instructions](../../backend/README.md#local-smoke-tests).

| Change | Reproduction | Scope |
| --- | --- | --- |
| Exact-pair automatic Search returns grouped context for the release's broad tier. | [Broad Search](accept-exact-pair-broad.mjs) | Explicit automatic mode, two existing grants, no glob, cap of 101–200, and no partial population promoted. |
| Rust References finds direct calls and bare function-value uses of a selected integer- or boolean-parameter function. | [Scalar-parameter References](accept-scalar-parameter-references.mjs) | Exact same-file grant, literal argument shapes, structural locations only. |
| TypeScript Related finds an exported async function and its exact named sibling import. | [Async TypeScript Related](accept-typescript-async-related.mjs) | First-line explicit primitive or void Promise annotation, two grants, locations only. |
| Invalid Read byte budgets return repair guidance that can be used for a successful retry. | [Read byte-budget validation](accept-read-byte-budget-validation.mjs) | Same file grants, same accepted limits, and no read on invalid input. |
| Directory Read displays already granted leading-dot labels in release order. | [Leading-dot directory](accept-leading-dot-directory.mjs) | Changes only ordering after label selection. Does not enumerate files, surface protected labels, or alter capped output. |
| The authenticated HTTP catalog reports the release's invocation status strings for its existing Read, Snapshot, and Search rows. | [Connector catalog status](http-catalog-invocation-labels.mjs) | Presentation metadata only. No new capability, session behavior, or permission. |

The existing moderate Search check retains its previous cases, compares
a supported broader request cap with tagged stock, and retains a
rejection above the supported cap.

The [retained line-validation check](accept-retained-line-type-receipt.mjs)
now verifies tagged type-error receipts for two inputs formerly
reported as generic refusals. Both still fail validation. The corrected
check ran against the same linked binary; its other controls are unchanged.
The [retained Definition check](accept-retained-scalar-parameter-definition.mjs)
likewise verifies one newly supported References result against the tagged
release while preserving its Definition and refusal controls.
