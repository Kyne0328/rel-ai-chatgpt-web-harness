# P40 backend/MCP verification

- Direct JavaScript impact can recognize one renamed named import from an
  already-granted exact sibling. It returns the same direct path/test evidence,
  not aliases or source text. The tagged index produces two identical edge
  rows in these fixtures. Rust reports one distinct syntactic edge, so this
  is a shared evidence comparison, not raw reply parity.
- Rust references can look through plain parentheses around already-supported
  expressions. Existing syntax/depth limits and exact one-file scope apply.
  Parenthesized callees do not become eligible; definition, hover, and trace
  keep their existing behavior.
- Directory listings use tagged display order only for an already-selected
  plain ASCII list strictly below its current cap. Capped or unsupported
  display labels keep their prior order. The tool still reports grant labels,
  not an on-disk inventory.

Run the standalone JavaScript navigation smoke after building the Linux backend:

```sh
python3 rust-port/backend/tests/backend-js-navigation-smoke.py /path/to/relai-service
```

It follows a plain named import with one Read call whose exact header ranges
come from Inspect. It checks both file digests and excludes bodies outside
the selected ranges and files outside the grant.

The tagged impact, references and directory replays each take an exact 1.3.0
checkout, prepared stock checkout, linked candidate, candidate SHA-256,
and `candidate` mode. Run them with pinned Node 26.8.2. The health role
test uses `--tag --stock --node --service --sha256 --assets`. It compares public
health counts to the live catalogs on isolated local roles. A separate
private fixture check compared 40 existing backend Projects fields across
eight synthetic cards; neither health nor Projects needed a patch.
