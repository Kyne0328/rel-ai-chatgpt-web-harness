//! Explicit INDEX -> worktree restore for one independently approved existing leaf.
#![cfg(target_os = "linux")]

use relai_managed_custody::scope::ManagedScope;
use crate::managed_live_tracked_blob::{HeldReview, RawSha256, capture_indexed_restore};
use crate::owned_index_restore_stdio::RestoreMount;
use crate::owned_review_session::attributes_clear;
use crate::owner_restore_admission::{ApprovedRestore, Denied, IssuedRestore};
use crate::released_owned_exact_edit::{
    MutationEffect, PinnedIndexRestore, RestoreOutcome, RestorePhase, restore_indexed,
};
use serde_json::{Value, json};
use std::fs::File;
use std::os::unix::fs::MetadataExt;

pub(crate) struct OwnedIndexRestoreSession {
    scope: ManagedScope,
}
fn hex(v: &[u8; 32]) -> String {
    const H: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for x in v {
        out.push(H[(x >> 4) as usize] as char);
        out.push(H[(x & 15) as usize] as char)
    }
    out
}
impl RestoreMount for OwnedIndexRestoreSession {
    fn attach(root: File, claim: &IssuedRestore) -> Result<Self, Denied> {
        let scope = ManagedScope::hold(root, &claim.leaf, claim.index, claim.indexed_oid)
            .map_err(|_| Denied)?;
        let leaf = scope.approved_leaf().metadata().map_err(|_| Denied)?;
        if leaf.dev() != claim.original_device || leaf.ino() != claim.original_inode {
            return Err(Denied);
        }
        Ok(Self { scope })
    }
    fn restore(&mut self, grant: ApprovedRestore<'_>) -> Result<Value, Denied> {
        let expected = grant.claim;
        let original = self.scope.approved_leaf().metadata().map_err(|_| Denied)?;
        if original.dev() != expected.original_device
            || original.ino() != expected.original_inode
            || !grant.still_authorized()
        {
            return Err(Denied);
        }
        let (git, objects, index) = self.scope.held_review_mount().map_err(|_| Denied)?;
        let owner = || {
            grant.still_authorized()
                && self.scope.current_scope()
                && attributes_clear(self.scope.root(), &git)
        };
        let held = HeldReview {
            root: self.scope.root(),
            git: &git,
            objects: &objects,
            index,
            current_owner: &owner,
        };
        let capture =
            capture_indexed_restore(held, RawSha256(expected.indexed_body)).map_err(|_| Denied)?;
        if capture.label() != expected.leaf {
            return Err(Denied);
        }
        let recheck = || capture.recheck().is_ok() && owner();
        let target = PinnedIndexRestore {
            parent: self.scope.root(),
            approved_file: self.scope.approved_leaf(),
            approved_leaf: capture.label(),
            approved_current_sha256: expected.original_body,
            approved_index_sha256: expected.index,
            approved_indexed_sha256: expected.indexed_body,
            stable_index: index,
            indexed_blob: capture.baseline(),
            recheck_index_blob_scope: &recheck,
        };
        let paths = [&expected.leaf];
        let done = restore_indexed(
            &target,
            if grant.preview {
                RestorePhase::Preview
            } else {
                RestorePhase::Apply
            },
        );
        match done {
            Ok(RestoreOutcome::Preview {
                would_restore,
                current_sha256,
                indexed_sha256,
                indexed_bytes,
            }) => Ok(json!({
              "ok":true,"workspace":expected.workspace,"mode":"paths","paths":paths,"dryRun":true,
              "wouldRestore":would_restore,"mutationEffect":"none","changedFiles":[],
              "currentSha256":hex(&current_sha256),"indexedSha256":hex(&indexed_sha256),"indexedBytes":indexed_bytes
            })),
            Ok(RestoreOutcome::AlreadyMatches { sha256, bytes }) => Ok(json!({
              "ok":true,"workspace":expected.workspace,"mode":"paths","paths":paths,"dryRun":false,
              "mutationEffect":"none","changedFiles":[],"verified":true,"currentSha256":hex(&sha256),"bytes":bytes
            })),
            Ok(RestoreOutcome::Restored {
                old_sha256,
                new_sha256,
                bytes,
            }) => Ok(json!({
              "ok":true,"workspace":expected.workspace,"mode":"paths","paths":paths,"dryRun":false,
              "mutationEffect":"applied","changedFiles":paths,"verified":true,
              "oldSha256":hex(&old_sha256),"newSha256":hex(&new_sha256),"bytes":bytes
            })),
            Err(f) if f.effect == MutationEffect::Unknown => Ok(json!({
              "ok":false,"workspace":expected.workspace,"mode":"paths",
              "mutationEffect":"unknown","possibleChangedFiles":paths,
              "error":"The attempted worktree restore could not be verified. Do not retry."
            })),
            Err(f) if f.staging_cleanup_unverified => Ok(json!({
              "ok":false,"mutationEffect":"none",
              "error":"The selected worktree file was not restored. Temporary file cleanup could not be verified."
            })),
            Err(_) => Err(Denied),
        }
    }
}
