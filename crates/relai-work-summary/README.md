# Work status summaries

This crate compacts a bounded, explicitly selected view of an existing
Work record. The host must already authorize the task and workspace.
Rust receives only summary fields and supplies no task lookup, state
mutation, continuity lookup, process action, or network operation.

The Linux local stdio candidate takes this path for eligible exact-ID
status calls. Other Work requests keep their original behavior.
