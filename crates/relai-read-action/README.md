# Exact-grant Read action

The Rust MCP service calls `ReadGrant::call` for ordinary files, ordered
line ranges, bounded large-file windows, local directory **grant labels**,
and named project skills from explicitly granted project skill files on stdio.
For ordinary local file reads, `new_with_sources` binds canonical `source:N/path`
labels to exact files under the configured secondary root. Secondary descriptors
are never exposed to other tool families, resource links, or connector reads.
A local stdio host constructs one `StdioReadSession` per connection; it
issues and redeems bounded, opaque links for eligible exact-granted text and
checked PNGs. Its receipts cannot be transferred to another connection and
redemption checks that the exact granted content has not changed.
A host constructs the grant from an independently authorized, configured
workspace root and exact paths. Never grant paths supplied by a tool call.
The Linux reader pins the root, checks file identity before and after reading,
and never exposes a writable handle. Other platforms cannot create a grant.

This scope does not replace the entire 1.3.0 `relai_read:default` binding:
user/extension skills, broader artifact transports and output spills still have
separate owners. Directory
labels are not a full filesystem walk. Production callers must not silently
retry a denied request under wider authority.
