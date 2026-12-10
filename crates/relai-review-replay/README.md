# Saved review replay

This crate verifies a saved review's payload checksum and constructs the
replay result. It reads no paths and does not grant access. The caller
selects and admits the checkpoint independently and supplies the exact
compact payload bytes from the original JavaScript serialization.

The Linux local stdio candidate uses the existing pinned native helper.
The staged verifier also uses this crate after its separate raw and payload
pins and strict custody checks succeed. Other installed transports keep
their host custody and receipt shape but verify the exact same bytes via
the packaged streaming Rust checksum. This does not change issuance or
authorize a record by matching its digest.
