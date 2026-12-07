//! Binds only the managed exact read-only review to verified Git facts.
#![cfg(target_os = "linux")]

use crate::default_loose_abbrev::default_prefixes;
use relai_managed_custody::scope::ManagedScope;
use crate::managed_live_tracked_blob::{
    ExpectedContents, ExpectedHead, ExpectedStaged, GitSha1, HeldReview, RawSha256,
    capture_staged_review, read_pair,
};
use crate::owned_review_stdio::ReviewMount;
use crate::owner_review_admission::{ApprovedRead, IssuedReview, Unavailable};
use crate::released_owned_exact_diff::{
    self as exact, ObjectPrefixes, VerifiedCapture, VerifiedStagedCapture,
};
use rustix::fs::{AtFlags, Mode, OFlags, openat, statat};
use serde_json::Value;
use std::fs::File;

pub(crate) struct OwnedReviewSession {
    scope: ManagedScope,
}

fn absent(dir: &File, leaf: &str) -> bool {
    matches!(
        statat(dir, leaf, AtFlags::SYMLINK_NOFOLLOW),
        Err(rustix::io::Errno::NOENT)
    )
}
pub(crate) fn attributes_clear(root: &File, git: &File) -> bool {
    if !absent(root, ".gitattributes") {
        return false;
    }
    let info = openat(
        git,
        "info",
        OFlags::DIRECTORY | OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        Mode::empty(),
    );
    match info {
        Ok(info) => absent(&File::from(info), "attributes"),
        Err(rustix::io::Errno::NOENT) => true,
        Err(_) => false,
    }
}
fn disclose_supported(b: &[u8]) -> bool {
    // Approval is exact for both byte versions; this additional local guard
    // refuses recognizable key/token envelopes even for ordinary filenames.
    let Ok(text) = std::str::from_utf8(b) else {
        return false;
    };
    let lower = text.to_ascii_lowercase();
    for marker in [
        "-----begin private key-----",
        "-----begin rsa private key-----",
        "-----begin ec private key-----",
        "-----begin openssh private key-----",
        "-----begin encrypted private key-----",
        "authorization: bearer ",
    ] {
        if lower.contains(marker) {
            return false;
        }
    }
    true
}

impl ReviewMount for OwnedReviewSession {
    fn attach(root: File, claim: &IssuedReview) -> Result<Self, Unavailable> {
        let scope = ManagedScope::hold(root, claim.path(), claim.index, claim.indexed_blob)
            .map_err(|_| Unavailable)?;
        {
            let (g, _, _) = scope.held_review_mount().map_err(|_| Unavailable)?;
            if !attributes_clear(scope.root(), &g) {
                return Err(Unavailable);
            }
        }
        Ok(Self { scope })
    }

    fn compare(&mut self, read: ApprovedRead<'_>) -> Result<Value, Unavailable> {
        let a = read.claim;
        let (git, objects, index) = self.scope.held_review_mount().map_err(|_| Unavailable)?;
        let live = || {
            read.still_in_review_window()
                && self.scope.current_scope()
                && attributes_clear(self.scope.root(), &git)
        };
        let held = HeldReview {
            root: self.scope.root(),
            git: &git,
            objects: &objects,
            index,
            current_owner: &live,
        };
        if let Some(head_blob) = a.staged_head_blob {
            let staged = capture_staged_review(
                held,
                ExpectedStaged {
                    head: ExpectedHead {
                        branch: &a.branch,
                        commit: GitSha1(a.commit_oid),
                        tree: GitSha1(a.tree_oid),
                    },
                    head_blob_sha1: GitSha1(head_blob),
                    head_sha256: RawSha256(a.base),
                    indexed_sha256: RawSha256(a.current),
                },
            )
            .map_err(|_| Unavailable)?;
            let fact = staged.selected_head();
            let left = staged.head_blob();
            let right = staged.indexed_blob();
            if staged.label() != a.path()
                || fact.branch != a.branch
                || fact.commit.0 != a.commit_oid
                || fact.tree.0 != a.tree_oid
                || left.sha1.0 != head_blob
                || right.sha1.0 != a.indexed_blob
                || !disclose_supported(&left.bytes)
                || !disclose_supported(&right.bytes)
            {
                return Err(Unavailable);
            }
            let old = default_prefixes(&objects, head_blob, a.indexed_blob, &live)?;
            let input = VerifiedStagedCapture::from_verified_custody(
                a.workspace(),
                staged.label(),
                &fact.branch,
                &left.bytes,
                &right.bytes,
                left.sha256.0,
                right.sha256.0,
                left.sha1.0,
                right.sha1.0,
                ObjectPrefixes::from_verified_policy(&old.0, &old.1),
            );
            let result =
                exact::project_staged(input, read.bytes as usize).map_err(|_| Unavailable)?;
            staged.recheck().map_err(|_| Unavailable)?;
            if default_prefixes(&objects, head_blob, a.indexed_blob, &live)? != old {
                return Err(Unavailable);
            }
            staged.recheck().map_err(|_| Unavailable)?;
            return Ok(result);
        }
        let capture = || {
            read_pair(
                &held,
                ExpectedContents {
                    indexed_sha256: RawSha256(a.base),
                    working_sha256: RawSha256(a.current),
                },
                Some(ExpectedHead {
                    branch: &a.branch,
                    commit: GitSha1(a.commit_oid),
                    tree: GitSha1(a.tree_oid),
                }),
            )
            .map_err(|_| Unavailable)
        };
        let pair = capture()?;
        let fact = pair.selected_head.as_ref().ok_or(Unavailable)?;
        if pair.label != a.path()
            || fact.branch != a.branch
            || fact.commit.0 != a.commit_oid
            || fact.tree.0 != a.tree_oid
            || !disclose_supported(&pair.baseline.bytes)
            || !disclose_supported(&pair.current.bytes)
        {
            return Err(Unavailable);
        }
        let prefixes = if pair.baseline.bytes != pair.current.bytes {
            Some(default_prefixes(
                &objects,
                pair.baseline.sha1.0,
                pair.current.sha1.0,
                &live,
            )?)
        } else {
            None
        };
        let input = VerifiedCapture::from_verified_custody(
            a.workspace(),
            &pair.label,
            &fact.branch,
            &pair.baseline.bytes,
            &pair.current.bytes,
            pair.baseline.sha256.0,
            pair.current.sha256.0,
            pair.baseline.sha1.0,
            a.indexed_blob,
            prefixes
                .as_ref()
                .map(|(left, right)| ObjectPrefixes::from_verified_policy(left, right)),
        );
        let result = exact::project(input, read.bytes as usize).map_err(|fault| {
            drop(fault.payload());
            Unavailable
        })?;
        // Observe the same approved current/index/ref fence again after projecting.
        // No previous or in-memory file bytes can stand in for the named file.
        let current = capture()?;
        if current.label != pair.label
            || current.baseline.bytes != pair.baseline.bytes
            || current.current.bytes != pair.current.bytes
            || !live()
        {
            return Err(Unavailable);
        }
        if let Some(old_prefixes) = prefixes {
            if default_prefixes(&objects, pair.baseline.sha1.0, pair.current.sha1.0, &live)?
                != old_prefixes
            {
                return Err(Unavailable);
            }
        }
        Ok(result)
    }
}
