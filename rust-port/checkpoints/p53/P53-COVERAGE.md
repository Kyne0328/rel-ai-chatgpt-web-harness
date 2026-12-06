# Backend and MCP verification at P53

The pinned Rel.AI 1.3.0 tag has 101 public tool/action bindings across
16 families. The [machine-readable ledger](p53-binding-ledger.json)
lists all 101 and pins the Linux executable used in verification.

| Evidence class | Bindings |
| --- | ---: |
| Current bounded affirmative evidence | 13 |
| Earlier bounded affirmative evidence only | 11 |
| No affirmative evidence established in this ledger | 77 |
| Full parity certified | 0 |

P53 strengthens existing rows for Hover, semantic Search, Audit, Snapshot,
and Read. The catalog labels do not count as an action. A repeated or
expanded fixture strengthens its row; it does not increase the number
of bindings with evidence.

This checkpoint does not close the ordinary Git history or Diagnostics
gaps, establish upgrades from real 1.3.0 data, or verify the desktop UI
or Windows/macOS releases.

## What the line count measures

The [preceding P52 tree](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/commit/3a2eab2ad8b1c7ce5735e9f4e972db15e0b64fd2)
contained 361,883 tracked UTF-8 text lines, including comments and blank
lines. Of those, 245,061 belong to the unchanged release tree outside
`rust-port/`. The port subtree contained 82,475 lines in Rust `src`
trees (including inline tests), 10,069 in separate tests and fixtures,
15,958 in checkpoint evidence, 2,238 in lockfiles, and 6,082 elsewhere.
The Rust source includes service startup, transport, access controls,
config, persistence, dashboard API support, analytics, and other
foundation beyond the public action list. A line count is not parity.

The rebuilt Linux backend passed all 122 required regression checks.
