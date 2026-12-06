//! Backend primitive for exactly one privately approved index-to-worktree
//! restore. Never dispatch this from public bytes or a read/edit capability.
use super::{
    AtomicLeaf, Checked, EditDigest, EditFault, EditFaultKind, LeafStamp, check_parent_and_scope,
    digest, metadata, name_of, named_stamp, parent_identity, publish_changed, read_stable,
    untouched,
};
use crate::managed_live_tracked_blob::IndexedBlob;
use crate::managed_tracked_index::{MAX_BASELINE_BYTES, StableIndex};
use std::fs::File;

/// These are already authenticated local writer-custody resources, not MCP
/// input. The approved existing leaf descriptor is held from the owner's
/// exact approval/attachment, never refreshed to fit stale approval.
pub(crate) struct PinnedIndexRestore<'a> {
    pub(crate) parent: &'a File,
    pub(crate) approved_file: &'a File,
    pub(crate) approved_leaf: &'a str,
    /// Worktree C the owner actually approved discarding.
    pub(crate) approved_current_sha256: EditDigest,
    /// Full raw SHA-256 of the exact still-held .git/index, not B's digest.
    pub(crate) approved_index_sha256: EditDigest,
    /// Independently approved raw SHA-256 of destination B.
    pub(crate) approved_indexed_sha256: EditDigest,
    pub(crate) stable_index: &'a StableIndex,
    /// B from the held exact stage-zero entry's actual local Git blob, not
    /// HEAD, history, a prior edit, downloaded/cache bytes or a request body.
    pub(crate) indexed_blob: &'a IndexedBlob,
    /// Rebind unchanged owner/lease, parent, config, actual index and selected
    /// object slot, both before and after publication. This must not recheck
    /// the old worktree leaf or mutable root mtime across staging/publication.
    /// No permission issuance, file writes or environmental lookups here.
    pub(crate) recheck_index_blob_scope: &'a dyn Fn() -> bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RestorePhase {
    Preview,
    Apply,
}

/// A preview does not imply an applied operation or durable receipt. Already
/// matched is verified equality without write. Restored means fresh exact
/// readback of the actual newly named file after sync, not a generic claim
/// that a Git process ran or any index/HEAD semantics changed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RestoreOutcome {
    Preview {
        would_restore: bool,
        current_sha256: EditDigest,
        indexed_sha256: EditDigest,
        indexed_bytes: usize,
    },
    AlreadyMatches {
        sha256: EditDigest,
        bytes: usize,
    },
    Restored {
        old_sha256: EditDigest,
        new_sha256: EditDigest,
        bytes: usize,
    },
}

fn approved_text(bytes: &[u8]) -> Checked<()> {
    if bytes.len() > MAX_BASELINE_BYTES {
        return Err(EditFaultKind::OutputTooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| EditFaultKind::UnsupportedFile)?;
    if text.char_indices().any(|(i, c)| {
        (c.is_control()
            && !matches!(c, '\t' | '\n')
            && !(c == '\r' && bytes.get(i + 1) == Some(&b'\n')))
            || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
    }) {
        return Err(EditFaultKind::UnsupportedFile);
    }
    Ok(())
}

fn verified_index_bytes<'a>(target: &PinnedIndexRestore<'a>) -> Checked<&'a [u8]> {
    let blob = target.indexed_blob;
    let binding = target.stable_index.binding();
    if binding.label() != target.approved_leaf
        || binding.full_index_sha256() != target.approved_index_sha256
        || binding.blob_sha1() != blob.sha1.0
        || blob.sha256.0 != target.approved_indexed_sha256
    {
        return Err(EditFaultKind::ScopeChanged);
    }
    // The v2 parser admitted exact selected stage-zero mode 100644. Recompute
    // both normal Git blob identity and the independent raw B pin over the
    // bytes before they are eligible to become new working-tree contents.
    approved_text(&blob.bytes)?;
    if binding.verify_worktree_before(&blob.bytes).ok() != Some(target.approved_indexed_sha256) {
        return Err(EditFaultKind::ScopeChanged);
    }
    Ok(&blob.bytes)
}

/// Single private operation. Caller must consume its own one-use restore
/// approval before apply; this primitive does not grant or consume authority.
/// It assumes separately held managed exclusivity (not a filesystem CAS
/// against unrelated writers) and ordinary raw-byte checkout configuration.
/// Does not touch Git index/HEAD or emit any command, raw text, log or receipt.
pub(crate) fn restore_indexed(
    target: &PinnedIndexRestore<'_>,
    phase: RestorePhase,
) -> Result<RestoreOutcome, EditFault> {
    let name = name_of(target.approved_leaf).map_err(untouched)?;
    if !crate::released_read::ordinary(target.approved_leaf) {
        return Err(untouched(EditFaultKind::InvalidInput));
    }
    let atomic = AtomicLeaf {
        parent: target.parent,
        approved_file: target.approved_file,
        recheck_scope: target.recheck_index_blob_scope,
    };
    // SAFETY: geteuid only reads the current process identity.
    let owner = unsafe { libc::geteuid() };
    let parent = parent_identity(atomic.parent, owner).map_err(untouched)?;
    check_parent_and_scope(&atomic, parent, owner).map_err(untouched)?;
    let next = verified_index_bytes(target).map_err(untouched)?;
    let pinned = metadata(atomic.approved_file).map_err(untouched)?;
    let pinned = LeafStamp::of(&pinned, owner).map_err(untouched)?;
    if pinned.identity.0 != parent.0
        || named_stamp(atomic.parent, &name, owner).map_err(untouched)? != pinned
    {
        return Err(untouched(EditFaultKind::StaleSource));
    }
    // Git's 100644 is the non-executable index class, not the precise
    // Unix worktree permissions. LeafStamp already rejects special,
    // executable, group/other-writable and non-owner-readable/writable
    // modes. Keep the actual checked mode (including private 0600).
    if pinned.size > MAX_BASELINE_BYTES as u64 {
        return Err(untouched(EditFaultKind::UnsupportedFile));
    }
    let (original, before) = read_stable(atomic.approved_file, owner).map_err(untouched)?;
    if original != pinned
        || named_stamp(atomic.parent, &name, owner).map_err(untouched)? != original
        || digest(&before) != target.approved_current_sha256
    {
        return Err(untouched(EditFaultKind::StaleSource));
    }
    approved_text(&before).map_err(untouched)?;
    let changed = before != next;
    if phase == RestorePhase::Preview || !changed {
        check_parent_and_scope(&atomic, parent, owner).map_err(untouched)?;
        let (fresh, contents) = read_stable(atomic.approved_file, owner).map_err(untouched)?;
        if fresh != original
            || contents != before
            || named_stamp(atomic.parent, &name, owner).map_err(untouched)? != original
        {
            return Err(untouched(EditFaultKind::StaleSource));
        }
        return Ok(if phase == RestorePhase::Preview {
            RestoreOutcome::Preview {
                would_restore: changed,
                current_sha256: target.approved_current_sha256,
                indexed_sha256: target.approved_indexed_sha256,
                indexed_bytes: next.len(),
            }
        } else {
            RestoreOutcome::AlreadyMatches {
                sha256: target.approved_indexed_sha256,
                bytes: next.len(),
            }
        });
    }
    publish_changed(&atomic, &name, owner, parent, original, &before, next)?;
    Ok(RestoreOutcome::Restored {
        old_sha256: target.approved_current_sha256,
        new_sha256: target.approved_indexed_sha256,
        bytes: next.len(),
    })
}

#[cfg(test)]
#[path = "released_owned_index_restore_tests.rs"]
mod tests;
