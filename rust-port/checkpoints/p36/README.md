# P36 backend/MCP verification

- Compact multi-file literal batches use the v1.3.0 continuation when the
  local encoded-byte cap did not withhold a match. Existing cap and exact
  grant selection are unchanged.
- Read errors identify which already-admitted range omitted both endpoints.
  Per-file validation precedes batch-default range validation, as in
  v1.3.0. All path admission still precedes semantic feedback.
- Successful ordinary stdio discovery reports the established target and
  supported protocol revision, and modern compatibility mode. This does not
  advertise additional capabilities or change accepted requests.
- The standalone Snapshot smoke uses synthetic exact grants and verifies
  full and capped output, including two project manifests and clean EOF.

The [P35 coverage ledger](P35-COVERAGE.md) is a dated evidence baseline, not a
percentage of the port. The three changes here do not establish full parity.

After building the Linux backend, run the new Snapshot smoke:

```sh
python3 rust-port/backend/tests/backend-snapshot-smoke.py /path/to/relai-service
```

To replay tagged read and search responses, supply their exact prepared 1.3.0
checkout and the pinned Node binary:

```sh
/path/to/pinned/node rust-port/checkpoints/p36/accept-read-range-feedback.mjs \
  /path/to/tagged-1.3.0 /path/to/prepared-stock /path/to/candidate CANDIDATE_SHA256 candidate
/path/to/pinned/node rust-port/checkpoints/p36/accept-whole-grant-compact.mjs \
  /path/to/tagged-1.3.0 /path/to/prepared-stock /path/to/candidate CANDIDATE_SHA256 candidate
python3 rust-port/checkpoints/p36/accept-discovery-version.py \
  --tag /path/to/tagged-1.3.0 --stock /path/to/prepared-stock --node /path/to/pinned/node \
  --prior /path/to/p35 --prior-sha256 P35_SHA256 \
  --candidate /path/to/candidate --candidate-sha256 CANDIDATE_SHA256
```
