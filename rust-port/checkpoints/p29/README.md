# P29 backend verification

This group builds on the published Linux Rust backend. It does not change
installer, desktop, or renderer code.

- A compact literal MCP batch can omit its redundant file selector when
  the active local grant names exactly one eligible ordinary file. The
  existing scope and limits are unchanged.
- Unsupported Ping and Prompts List calls continue to return an error.
  The verified negotiated stdio cases now return v1.3.0's method-not-found
  reply. Neither capability is advertised or enabled.
- The diagnostics preference reader can display the existing normalized
  preference from an eligible old config even when the original file is
  not editable. Read checks used disposable fixtures; write eligibility
  and telemetry behavior are unchanged.

The linked Linux service passed the asset-free smoke, all six new compact
batch cases and six retained controls, and 18 protocol response corrections.
The old automatic-search checks still pass. The settings reader was compared
directly to 13 stock inputs using isolated config fixtures; three ambiguous
inputs still fail closed.

## From a clean checkout

Use the locked build in [the backend README](../../backend/README.md).
Run the new smoke using Python 3 and the resulting Linux executable:

```sh
python3 rust-port/backend/tests/backend-smoke.py /path/to/relai-service
```

It uses only disposable configuration and ordinary local stdio. It does not
need renderer assets, Node, a network connection, a real workspace, or an
account. It checks help, four positive protocol replies before stdin closes,
clean exit, and unchanged fixtures.

`accept-sole-grant-batch.mjs` is a separate differential replay. It needs the
tagged 1.3.0 source checkout, a matching prepared stock checkout with Node
dependencies installed, the exact pinned Node 26.8.2 executable (its digest is
checked), and the candidate binary and its SHA-256:

```sh
/path/to/pinned/node rust-port/checkpoints/p29/accept-sole-grant-batch.mjs \
  /path/to/tagged-1.3.0 /path/to/prepared-stock /path/to/relai-service \
  SERVICE_SHA256 candidate
```
