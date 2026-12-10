# Work status summaries

This crate compacts a bounded, explicitly selected view of an existing
Work record. The host must already authorize the task and workspace.
Rust receives only summary fields and supplies no task lookup, state
mutation, continuity lookup, process action, or network operation.

The pinned Linux helper takes the complete compact-summary path for
eligible exact-ID status calls. Ordinary Work recovery summaries use the
same eligibility, history window and activity/evidence fallback through
the packaged Work History WASM. The portable cursor receives only facts
about which rows are present; their text and IDs stay in the owner.
