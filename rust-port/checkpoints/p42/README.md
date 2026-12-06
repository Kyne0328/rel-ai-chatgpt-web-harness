# P42 backend/MCP verification

The ordinary authorized local HTTP connector now omits an empty
`skipped` array for a successful explicit compact read returning one complete,
nonempty file item, as v1.3.0 does. Rust still records its existing read
evidence against the unmodified internal reply before it serializes the
outgoing response. Other transports, failed/partial/truncated reads,
nonempty skipped lists, and declined requests are unchanged.

For the strict comparison with two scoped ordinary HTTP reads, run
`../p41/accept-http-read.mjs` with pinned Node and
`--tag --stock --node --service --sha256 --assets --expect-skipped-absent`.
This does not add a tool, grant, provider, or login mechanism.

The full HTTP Snapshot→Read smoke uses two exact synthetic grants.
Snapshot provides the Read path; the result is checked against the exact
UTF-8 bytes and full-file digest. Responses drain normally and files stay
unchanged. The standalone application metadata smoke checks that
Dashboard, release notes, and health show the same release version and
that the named identity fields match v1.3.0.

The named project-skill replay covers 15 existing byte-budget cases
against v1.3.0, including partial UTF-8 scalars. It changes neither
instructions nor behavior and does not follow any skill text.

Qualified Rust Definition can now follow the same checked one-line
`crate::module::function` path with spaces or tabs around the two
separators. It uses the same previously granted files, positions and
digest. Comments, line breaks, other path forms and all other actions
remain at their prior scope.

The Definition replay takes exact tag, prepared stock, candidate,
candidate SHA-256, and `candidate`. For the HTTP workflow, run:

```sh
python3 rust-port/backend/tests/backend-http-workflow-smoke.py \
  /path/to/relai-service --sha256 SERVICE_SHA256 --assets /path/to/matched/public
```
