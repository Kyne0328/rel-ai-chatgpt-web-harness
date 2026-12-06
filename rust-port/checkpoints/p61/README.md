# P61 backend and MCP behavior

These changes improve existing scoped actions. They do not authorize
additional files, add an MCP action, or switch to a language provider.

| Change | Acceptance check | Scope |
| --- | --- | --- |
| Auto Search returns grouped context for fully observed moderate results across two exact grants. | [Moderate grouped Search](accept-exact-pair-moderate.mjs) | Explicit auto mode, no glob, and an integer result limit of 21–100. No scan outside the two files or promotion of incomplete results. |
| Definition recognizes a same-file function with a single named integer or boolean parameter. | [Scalar-parameter Definition](accept-scalar-parameter-definition.mjs) | The matching bare call or function-value anchor stays within the same already granted Rust file. Syntax only, not type checking. |
| TypeScript Related locates a matching explicitly typed integer or boolean constant and its named sibling import. | [TypeScript Related constants](accept-typescript-const-related.mjs) | Two existing exact grants. Location metadata only, without returning the initializer, resolving imports, or evaluating code. |
| Invalid numeric Read line bounds return an ordered, retryable repair receipt. | [Line-bound validation](accept-line-bound-validation.mjs) | Ordinary exact-file or batch scopes. Preserves type-error precedence, file permissions, accepted bounds, and connector behavior. |

A focused Rust source check also repairs a stale rejection assertion:
an invalid string value `ignoreCase: "true"` is rejected; the intentional
boolean case-insensitive mode is retained. This is not evidence that the
entire Cargo unit suite is green.

The [transport round trip](http-stdio-definition-roundtrip.mjs) searches
over authenticated local HTTP, resolves the selected anchor over stdio,
and uses the resulting exact location for a 35-byte CRLF HTTP Read.
Definition remains unavailable over HTTP.

The private Tidy component can compare a future owner-attested plan
and journal readback for the same scope, private store, instance, and
expiry. This component has no persistence, real owner producer, or MCP
binding. It cannot substitute for an authorization check.
