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
and never exposes a writable handle. Windows and macOS support their own
explicit ordinary file grants; Linux directory grants are not portable.

The Linux x64 package uses one private descriptor-backed ordinary-file Read
owner for eligible requests involving one to four distinct primary files.
The existing host admits each file under its principal and workspace rules
and passes only ordered, already opened read-only descriptors and bounded
presentation settings. Rust computes the complete result, including raw
hashes, file order, line windows, edit guidance, and binary skips. It matches
the installed reader's lossy UTF-8 and binary sampling behavior. The host
rechecks descriptor custody before returning that result unchanged; an
admitted failure does not retry through the older reader.

This scope covers installed stdio and the existing authenticated
static-bearer HTTP route. The host can bind a configured secondary
`source:N/path` to its existing read-only source, pin each independent root
through disclosure, and return primary and secondary files in the same
ordered batch. Secondary entries retain their read-only guidance. The
helper never sees root paths or chooses a source from the display label.
Single whole-file reads retain the physical 16 KiB limit and enough response
budget for lossy UTF-8. Large, ambiguous, or otherwise unsupported requests
stay on their existing route.

Ordinary files that use the portable package route (including larger files,
sessions, and platforms without the Linux sidecar) also use the canonical
Rust file metadata and edit-advisory projector. The mandatory Read WASM
computes file shape, interpolation markers, guidance, and the receipt fields
without retaining paths or content. The host still authorizes/opens the file,
owns its cache, stats and raw digest, and binds the verified display label
and selected content. A missing or invalid Read module does not re-enable
the JavaScript projector. This is a presentation cut, not a replacement of
the host filesystem authority.

The installed Linux x64 stdio package also uses this crate's filesystem walk
for an admitted ordinary directory beneath the primary workspace. It hands
over only the pinned selected directory and bounded presentation and
exclusion settings; the helper starts there, respects that directory's
collection policy, and returns the complete listing. The host still controls
workspace and path admission and checks custody before disclosing the result.
This transport handoff does not enable root, secondary-source, or
HTTP directory requests and does not establish parity with all filesystem
types, names, collation versions, or policy sizes.

For named project skills, the installed Linux x64 stdio host can pin the
configured primary workspace's fixed `.agents/skills` directory. Rust
checks the ordinary `SKILL.md` candidates there in released lookup order,
reads the winning project entry, rechecks its observation, and returns its
structured content as data. This does not grant permission to execute or
follow skill instructions. A stable project miss or excluded shape leaves
the normal extension and user skill lookup unchanged.

Retained command output uses the same packaged Linux helper for applicable
requests, but the trusted host must first match the reference to the
existing Work or workspace-and-principal owner. The Rust action receives a
held descriptor, an opaque reference and bounded cursor options; it never
opens a pathname or recreates that ownership decision. It returns exact
byte cursors, including base64 when a chunk is not valid UTF-8, and
preserves the line-read behavior for files within the native limit. Other
platforms and requests outside that bounded route retain their existing
reader.

For primary-workspace artifacts up to 4 MiB, the installed Linux x64 stdio
host admits and pins the exact file, and Rust computes the digest used for link
issuance and verifies and encodes the bytes on redemption. The host retains
the token, its signing authority, principal binding, expiration and fresh
workspace permission check. The helper never receives the token, URI or
pathname. Out-of-scope artifact transports and input shapes retain the
original reader.

These scopes do not replace the entire 1.3.0 `relai_read:default` binding:
user/extension skills, broader artifact transports and output reads outside
this packaged path still have separate owners. Directory
labels are not a full filesystem walk. Production callers must not silently
retry a denied request under wider authority.


Explicit Linux directory metadata grants use the stdio startup variable
`REL_AI_MCP_READ_DIRECTORIES` (a JSON array of exact non-root primary labels)
beside `REL_AI_MCP_READ_WORKSPACE`. It can coexist with exact file grants but
does not authorize reading the contents of a descendant or enumerating its
parent. An ordinary request without this authority still sees only its
existing exact-file-label projections. Connector and other tools cannot use
the directory grants. The live listing reads the selected directory's
`.relaiignore` (not `.gitignore`); it uses the workspace's configured
exclusions, generated-directory and sensitive-label rules, and fixed caps.
The current bounded local implementation sorts with English ICU collation,
keeps private agent metadata directories excluded, requires supported Linux
directory descriptors and safe labels, and refuses
unavailable or oversize policy rather than silently returning wider results.
It does not establish installed-path parity, non-English locale parity,
arbitrary configured workspace or secondary directory traversal, or Windows.


A normal host can explicitly bind the configured workspace's exact path
spellings to the existing grant at startup. A Read request resolves them to
the already authorized alias without looking up request paths. These spellings
neither grant paths nor grant another workspace; ambiguous contexts still
require the alias. Unsupported spellings get a generic refusal.
