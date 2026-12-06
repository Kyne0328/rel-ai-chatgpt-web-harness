# Literal search within one loaded task page

The released Sessions list's name filter operates on **already loaded
cards**. A miss does not mean the full retained history has no match: a
user can load older rows and then filter those rows. The release's
separate background context search can initialize an auxiliary SQLite
index. This preview never uses that path or creates an index.

`relai-history-list-search-preview PRIVATE_FIXTURE_DIR` filters one approved
loaded task page, reread with the existing scoped `HistoryReader::task_page`
from the same known, owner-controlled, closed `source.sqlite`. It inherits
the existing preflight, snapshot-filename and scope limits and additionally
caps the sample at 512 KiB. It does not select a directory, a task owner
or a backup, scan unloaded pages, or accept a live profile. On a real
application boundary a trusted owner must derive the authorized
workspace/principal and retain the capture during this operation; the
fingerprint field is a fixture filter, not a user credential.

The caller supplies a compact JSON object followed by LF and closes stdin.
The frame is at most 4096 bytes. Supply `workspace`, `principalFingerprint`
and one nonempty printable ASCII literal `term` (up to 64 bytes, trimmed
before matching). `limit` is 1–8, default 8, and `maxResponseBytes` is
2048–8192, default 4096. Use the same cursor, page size and byte cap that
produced the loaded page. The term does not have wildcard or regexp syntax.
Case-insensitive substring matching uses only the existing public-safe
work ID, workspace label, and task title in displayed order. This is
the **loaded name/ID/workspace subset**, not all text searchable in the
released dashboard. Objective, summaries, operation details and events
are not matching inputs.

Example response (only positions in the already authorized page):

```json
{"contractVersion":1,"fixtureOnly":true,"readOnly":true,"loadedOnly":true,"fields":["work_id","workspace","title"],"loadedRows":2,"matchCount":1,"positions":[1],"olderRowsUnsearched":true}
```

Positions are zero-based after the existing page's normal display bounds.
No term, title, ID, timestamp, path, raw event, digest, cursor, or payload
is returned. `olderRowsUnsearched` remains true when this page says more
rows are available; a zero-match result must not be presented as an
exhaustive search. An invalid scope, unsafe snapshot, or stale continuation
does not produce search results.

## Pair the cursor with the original capture

The first page supplies neither `cursor` nor `captureSeal`. An already
loaded older page supplies both the unchanged scoped release cursor that
was used to load it, and the private seal recorded for its capture. The
seal is a continuity check only; it is not a bearer or proof of access.
It is computed at original capture/load by the trusted owning caller,
and stored in memory with its page. Do not attach an old cursor to a new
capture seal. Fresh capture, workspace, principal, hide/close or selection
change invalidates the retained page state.

For a launcher or test, the seal is lowercase SHA-256 over these consecutive
bytes, without separators:

1. UTF-8 `relai-history-list-capture-v1` followed by one NUL.
2. Root device and inode, followed by the SQLite file device, inode and byte
   length, as unsigned 64-bit big-endian values.
3. SQLite POSIX modification seconds and nanoseconds, followed by change
   seconds and nanoseconds, as signed 64-bit big-endian values.
4. Raw 32-byte SHA-256 of the sealed SQLite file.

The helper checks this seal before accepting a continuation and the same
stamp again before returning. Thus an identical backup in a new directory
is a new capture. Metadata or digest is private to the owning flow and
must not be logged or displayed. The existing release cursor has its own
workspace/principal/kind check and wire format; none of that changes.

## Replay (disposable only)

From `rust-port`, with the cached toolchains and pinned sibling release
`d3fe775b8f61d858c6e205fba970bc4a21f43376`:

```sh
cargo build --offline --locked --bin relai-history-list-search-preview --bin relai-history-preflight
node replay-history-list-search.mjs
```

The replay uses the actual pinned Sessions filter and its loaded task
facts, plus the released scoped task page and maintenance capture. Only
the synthetic release comparator creates an optional index. The Rust
preview never returns an event-only or summary-only match, even when the
index separately finds it. Tests cover older-page visibility, literal
punctuation and case, scope fences, stale and identical-but-distinct
captures, and unchanged sealed bytes. No live database, network, export,
desktop wiring, or profile mutation is involved.
