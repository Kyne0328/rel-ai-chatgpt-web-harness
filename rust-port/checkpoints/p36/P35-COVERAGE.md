# Rust backend/MCP evidence at P35

**The port is not complete.** Rel.AI 1.3.0 registers **101 public tool/action
bindings across 16 tool families**. The [binding ledger](p35-binding-ledger.json)
classifies each binding exactly once by the evidence available at P35 closeout:

| Evidence class | Bindings | Meaning |
| --- | ---: | --- |
| P35 positive, restricted | 2 | Tagged fixtures verify part of `relai_read:default` and `relai_search:text` on the P35 Linux executable. |
| Earlier positive, restricted | 16 | P26 recorded a positive request for a restricted path. These are not counted as reverified on P35. |
| Not established by these checks | 83 | No qualifying positive action witness in the two evidence sets. This does **not** mean the code is absent. |

The P26 evidence set had 18 positives across seven families. The two P35
actions above were already among those 18. New argument forms and additional
test cases strengthen an existing row; they do not increase the binding count.
**No binding or family is signed off for full parity by this ledger.**

## What the P35 checks did

- [File reads](../p35/README.md): Seven bounded-prefix forms and 11 retained
  forms matched the release. Twenty-three refusal controls passed.
- [Text search](../p34/README.md): Six cases with an omitted selector and
  six explicit-selector controls matched. Both Git and non-Git fixtures
  were compared (24 tagged calls). Twelve refusal controls passed.
- Catalog visibility, measured independently with `tools/list`: no grant
  listed no families; one or two text file grants listed Read, Search and
  Snapshot; one Rust source grant also listed Inspect. This is **four
  names across four profiles**, not four fully ported families.
- Evidence below the public binding level is kept separate. For example,
  the [Snapshot connector comparisons](../p32/README.md) verified specific
  response fields on synthetic data, not the complete HTTP connector.
  A listed name, a refusal or an internal helper passing cannot establish
  a successful public action. HTTP health and resource methods are outside
  the action-registry denominator.

## Completion gate

Every in-scope binding needs an explicit contract and appropriate end-to-end
evidence through the released interface, including grants, error behavior
and applicable transports. Backend acceptance must also cover state and
restart behavior and the supported platforms. Unrun paths remain open.
This Linux-only ledger is evidence for selecting the next missing test, not
a percentage of implementation effort or desktop/frontend completion.

**Revisions:** [stock 1.3.0](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/commit/d3fe775b8f61d858c6e205fba970bc4a21f43376);
[P35 source](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/commit/8a8eae57aa3d8a5cb9492504a7b4d6533f5bf142).
P35 Linux service SHA-256:
`7c7de5b8501fb4fde45cf118168b770efd269e0f666e872275a2b70cdd384a9c`.
