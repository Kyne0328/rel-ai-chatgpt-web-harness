//! Compose the private owner, exact index and real writer. Not a registry hook.
//! Only an exact normal-service owned launch may construct and drive this lane.
#![cfg(target_os = "linux")]

use relai_managed_custody::scope::ManagedScope;
use relai_owned_edit::journal::{ApplyRecord, ReceiptSink};
use relai_managed_custody::offer::{Direction, IssuedEdit, OwnerEditConnection};
use relai_owned_edit::intake::{
    self as intake, EditUnavailable, FileOutcome, ObservedLeaf, TrustedOneLeaf,
};
use crate::released_owned_exact_edit::{
    self as writer, EditPhase, ExactReplacement, MutationEffect, PinnedExactTarget,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::os::unix::fs::MetadataExt;

fn digest(v: &[u8]) -> [u8; 32] {
    Sha256::digest(v).into()
}

fn decode<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() != N * 2
        || !s
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    {
        return None;
    }
    fn nib(c: u8) -> u8 {
        if c.is_ascii_digit() {
            c - b'0'
        } else {
            c - b'a' + 10
        }
    }
    let mut decoded = [0_u8; N];
    for (i, p) in s.as_bytes().chunks_exact(2).enumerate() {
        decoded[i] = nib(p[0]) * 16 + nib(p[1]);
    }
    Some(decoded)
}

pub(crate) struct ManagedEditSession {
    owner: OwnerEditConnection,
    scope: ManagedScope,
    receipts: ReceiptSink,
}

pub(crate) struct EditReply {
    pub(crate) value: Value,
    /// The transport must acknowledge only if this successful Preview reply,
    /// on this exact connection, was fully flushed. Failed send cannot grant.
    pub(crate) preview_receipt_pending: bool,
}

impl EditReply {
    fn refusal() -> Self {
        Self {
            value: EditUnavailable.payload(),
            preview_receipt_pending: false,
        }
    }
}

impl ManagedEditSession {
    pub(crate) fn attach(root: File, receipts: File, claim: IssuedEdit) -> Option<Self> {
        let scope = ManagedScope::hold(
            root,
            claim.rel_path(),
            decode(claim.index_sha256())?,
            decode(claim.tracked_blob_sha1())?,
        )
        .ok()?;
        let receipts = ReceiptSink::bind(receipts, scope.root()).ok()?;
        let raw = scope.held_bytes().ok()?;
        let expected = decode::<32>(claim.before_sha256())?;
        if digest(&raw) != expected
            || (claim.direction() == Direction::Forward
                && scope.verify_tracked_base(&raw).ok() != Some(expected))
        {
            return None;
        }
        Some(Self {
            owner: OwnerEditConnection::new(claim),
            scope,
            receipts,
        })
    }

    pub(crate) fn note_preview_delivered(&mut self) -> bool {
        self.owner.preview_delivery()
    }

    pub(crate) fn tool(&self) -> Option<Value> {
        let claim = self.owner.claim_for_request()?;
        intake::tool(Some(&TrustedOneLeaf {
            workspace: claim.workspace(),
            path: claim.rel_path(),
            expected_sha256: decode(claim.before_sha256())?,
            approved_old_text_sha256: decode(claim.old_text_sha256())?,
            approved_new_text_sha256: decode(claim.new_text_sha256())?,
            allow_apply: self.owner.allows_apply(),
        }))
    }

    pub(crate) fn request(&mut self, args: &Value, operation_id: &str) -> EditReply {
        self.try_request(args, operation_id)
            .unwrap_or_else(EditReply::refusal)
    }

    fn try_request(&mut self, args: &Value, operation_id: &str) -> Option<EditReply> {
        // Copy just independent exact pins. The request never carries authority.
        let (expected, old, new, after, direction) = {
            let c = self.owner.claim_for_request()?;
            (
                decode(c.before_sha256())?,
                decode(c.old_text_sha256())?,
                decode(c.new_text_sha256())?,
                decode(c.after_sha256())?,
                c.direction(),
            )
        };
        if !self.scope.current_scope() {
            return None;
        }
        // Admitted<'a> uses a unified args/owner lifetime. Keep independent
        // identities in local strings so spending owner does not invalidate
        // references into the approved request or the copied exact claim.
        let (workspace, path) = {
            let c = self.owner.claim_for_request()?;
            (c.workspace().to_owned(), c.rel_path().to_owned())
        };
        let trusted = TrustedOneLeaf {
            workspace: &workspace,
            path: &path,
            expected_sha256: expected,
            approved_old_text_sha256: old,
            approved_new_text_sha256: new,
            allow_apply: self.owner.allows_apply(),
        };
        let admitted = intake::admit(args, Some(&trusted)).ok()?;
        let original = self.scope.held_bytes().ok()?;
        let metadata = self.scope.approved_leaf().metadata().ok()?;
        let planned = admitted
            .prepare(ObservedLeaf {
                bytes: &original,
                mode: metadata.mode(),
                nlink: metadata.nlink(),
            })
            .ok()?;
        if planned.after_sha256() != after || !planned.changed() {
            return None;
        }
        let req = planned.request();
        if req.workspace() != workspace
            || req.path() != self.scope.approved_label()
            || req.expected_sha256() != expected
        {
            return None;
        }
        if direction == Direction::VerifiedInverse {
            let s = std::str::from_utf8(&original).ok()?;
            let restored = s.replacen(req.old_text(), req.new_text(), 1);
            if self.scope.verify_tracked_base(restored.as_bytes()).ok() != Some(after) {
                return None;
            }
        }
        let scope_ok = || self.scope.current_scope();
        let target = PinnedExactTarget {
            parent: self.scope.root(),
            approved_file: self.scope.approved_leaf(),
            approved_leaf: self.scope.approved_label(),
            approved_before: expected,
            approved_needle: old,
            approved_replacement: new,
            approved_after: after,
            recheck_scope: &scope_ok,
        };
        let (phase, is_preview) = match req.phase() {
            intake::Phase::Preview => (EditPhase::Preview, true),
            intake::Phase::Apply => (EditPhase::Apply, false),
        };
        if !is_preview && !self.owner.consume_apply() {
            return None;
        }
        let result = writer::exact_edit(
            &target,
            ExactReplacement {
                phase,
                expected_sha256: expected,
                old_text: req.old_text(),
                new_text: req.new_text(),
            },
        );
        if is_preview {
            let proof = result.ok()?;
            if !proof.dry_run
                || proof.effect != MutationEffect::None
                || proof.new_sha256 != after
                || proof.bytes != planned.after_bytes()
                || proof.old_sha256 != expected
            {
                return None;
            }
            return Some(EditReply {
                value: planned.preview(operation_id).ok()?,
                preview_receipt_pending: true,
            });
        }
        let effect = match result {
            Ok(m) if m.effect == MutationEffect::Applied && m.verified => {
                if !self.scope.current_scope() {
                    FileOutcome::UnknownAfterAttempt
                } else if let Ok(receipt) = self.receipts.record(self.scope.root(), ApplyRecord {
                    op:operation_id, workspace:&workspace,leaf:&path,
                    direction:if direction==Direction::Forward {"forward"} else {"verified-inverse"},
                    old:m.old_sha256,new:m.new_sha256,bytes:m.bytes
                }) {
                    if !self.scope.current_scope() {
                        FileOutcome::UnknownAfterAttempt
                    } else {
                        let value=planned.journaled_apply(operation_id, m.old_sha256,m.new_sha256,m.bytes,receipt);
                        return Some(EditReply {value,preview_receipt_pending:false});
                    }
                } else {
                    FileOutcome::VerifiedFileOnly {current_sha256:m.new_sha256,current_bytes:m.bytes}
                }
            }
            Ok(m) if m.effect == MutationEffect::None => FileOutcome::NoWrite {
                current_sha256: m.old_sha256,
                current_bytes: m.bytes,
            },
            Err(e) if e.effect == MutationEffect::None => FileOutcome::RejectedBeforeAttempt,
            _ => FileOutcome::UnknownAfterAttempt,
        };
        Some(EditReply {
            value: planned.apply_effect(effect),
            preview_receipt_pending: false,
        })
    }
}
