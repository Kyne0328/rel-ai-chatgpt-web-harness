# Released local health and connection diagnostics

`GET /health` is the original anonymous loopback health route, behind the
normal service's GET and local Host/origin policy. It never returns a cookie,
launch secret, configuration path or saved connection record. The released
`ok` means "not failed"; it is not evidence that an MCP route is mounted.

| Normal listener | Server status | Advertised transports | Auth | Tool count |
|---|---|---|---|---|
| Dashboard only | stopped | none | disabled | 0 |
| Owner bearer, no file grant | ready | streamable-http | bearer | 0 |
| Owner bearer with a file grant | ready | streamable-http | bearer | exact listed tools |

The count is for the normal owner bearer, not an inference about separately
authorized work sessions. The complete release manifest is not mounted, so
`toolManifestVersion` is empty rather than borrowing its released digest.
There is no anonymous MCP allowance in the Dashboard-only mode.

`GET /api/connection` is the original connection summary shape, protected
by the Dashboard session cookie. The bootstrap and MCP bearer are not
credentials for this endpoint. It describes the running local listener
and supplies only the approved configuration's state-path labels when
available. It never loads a saved profile or dotenv, probes a network
endpoint, or issues connection instructions to a service the port does not
ship. A local bearer configuration is not a verified authentication.
No live authentication history, ChatGPT request, or tunnel is reported.
The renderer's remote `activityStatus` remains stopped even when the
local transport's own `status` is ready.

From `rust-port` with the exact 1.3.0 prepared sources and a previously
built normal Rust service:

```sh
node replay-release-health.mjs
```

The isolated replay compares the released health handler and actual
release service to four actual normal Rust starts (including an unconfigured
shell), checks the grants
against the actual local MCP list, runs the released connection selector,
and checks cookie separation, unchanged private fixture files, and
managed shutdown. The releases run on loopback only with disposable
files, no external account, service, or network access.
