# P41 backend/MCP verification

- Exact-symbol semantic search can match the bounded one-line declaration
  header of a `pub(crate) fn` in the sole granted ordinary Rust file.
  It does not return the body, resolve types, or query an index.
- The standalone Rust References→Read smoke uses returned positions to
  select two exact line windows. It checks UTF-16 source coordinates,
  file identity, the absence of ungranted data and a clean stdio exit.
- The two-file Read replay compares 22 ordinary requests with v1.3.0,
  including the guidance thresholds, UTF-8 boundaries and ordered ranges.
  File access and byte allowances are unchanged.

```sh
python3 rust-port/backend/tests/backend-rust-reference-workflow-smoke.py /path/to/relai-service
```

The scoped tests target the Linux backend. They are not a claim of
general repository access, full tool parity or desktop completion.

Related now recognizes a single renamed named JavaScript import when
queried by its original exported symbol across two exact sibling grants.
The response contains only the two already-supported first-line previews.
It does not add alias resolution, ranking, or released index body excerpts.

An ordinary local HTTP connector replay checks two successful compact
Read requests with one exact synthetic grant. It compares file bytes,
ranges, guidance and human-readable text, then confirms response drain,
connection closure and managed EOF. Stock omits an empty skipped list
that the Rust response still includes; provider timeline fields are not
claimed. The test takes `--tag --stock --node --service --sha256 --assets`.

Dashboard health findings use tagged numeric order for supported project
labels, so `project-2` precedes `project-10`. Existing findings, configured
workspaces, and fallback ordering for other labels are retained. The
standalone health finding smoke takes `--prior --prior-sha256 --service
--sha256 --assets` (prior is P40). No UI-rendering claim.
