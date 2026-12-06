//! Rotating modal proof. Only the service's current typed dispatcher may
//! create the lease; HTTP and the existing one-shot route never use it.
use super::{NativeCreateResult, PrimaryReceipt, WorkspaceWrites};
use crate::{
    browse_bootstrap::PeerLease,
    events::Events,
    native_browse_dispatch::{Gesture, NativeCreate, View},
};
use std::cell::Cell;
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};
use tokio::sync::oneshot;

const START: u8 = 1;
const PUBLISH: u8 = 2;
const REVOKE: u8 = 4;

pub(crate) struct OwnedModalWrite {
    view: View,
    document: PeerLease,
    flags: Arc<AtomicU8>,
}
impl OwnedModalWrite {
    pub(crate) fn for_registered_view(view: View, document: PeerLease) -> Self {
        Self {
            view,
            document,
            flags: Arc::new(AtomicU8::new(0)),
        }
    }
    pub(crate) fn revoke(&self) {
        self.flags.fetch_or(REVOKE, Ordering::AcqRel);
    }
    fn start(&self, actual: Gesture, operation: &NativeCreate) -> Option<WriteScope> {
        if actual.view != self.view || operation.gesture() != actual || !self.document.live() {
            return None;
        }
        self.flags
            .compare_exchange(0, START, Ordering::AcqRel, Ordering::Acquire)
            .ok()?;
        Some(WriteScope {
            document: self.document.clone(),
            flags: Arc::clone(&self.flags),
        })
    }
}
impl Drop for OwnedModalWrite {
    fn drop(&mut self) {
        self.revoke();
    }
}
#[derive(Clone)]
struct WriteScope {
    document: PeerLease,
    flags: Arc<AtomicU8>,
}
impl WriteScope {
    fn live(&self) -> bool {
        self.document.live() && self.flags.load(Ordering::Acquire) & REVOKE == 0
    }
    fn claim_publication(&self) -> bool {
        // Retirement and first publish contend on the same atomic. Recheck
        // the independent document owner on either side. Once a publication
        // won, later modal withdrawal cannot undo part of a transaction.
        self.document.live()
            && self
                .flags
                .compare_exchange(START, START | PUBLISH, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            && self.document.live()
    }
    fn outcome_for_live_recipient(&self, outcome: NativeCreateResult) -> NativeCreateResult {
        if self.flags.load(Ordering::Acquire) & PUBLISH != 0 && !self.live() {
            NativeCreateResult::Unknown
        } else {
            outcome
        }
    }
}

pub(crate) enum ScopedNativeCreate {
    Busy,
    Rejected,
    Running(NativeWriteJob),
}
pub(crate) enum NativeWritePoll<T> {
    Pending,
    Ready(T),
    Lost,
    AlreadyObserved,
}

/// Proof from the *worker join*, never from a dropped reply receiver,
/// timeout or semaphore sample. Other ordinary writes may acquire the
/// shared slot immediately after this one releases it.
pub(crate) struct NativeWriteDrain {
    gesture: Gesture,
}
impl NativeWriteDrain {
    pub(crate) fn gesture(&self) -> Gesture {
        self.gesture
    }
}

/// Keep this handle in the document's old-modal drain state even after the
/// UI lost its response. Only the independent drain receipt permits RFB1
/// RETIRED (in conjunction with old pipe/pin/outbound disposal).
pub(crate) struct NativeWriteJob {
    answer: Option<oneshot::Receiver<NativeCreateResult>>,
    drain: Option<oneshot::Receiver<NativeWriteDrain>>,
}
impl NativeWriteJob {
    pub(crate) fn abandon_reply(&mut self) {
        self.answer.take();
    }
    pub(crate) fn poll_reply(&mut self) -> NativeWritePoll<NativeCreateResult> {
        poll(&mut self.answer)
    }
    pub(crate) fn poll_drained(&mut self) -> NativeWritePoll<NativeWriteDrain> {
        poll(&mut self.drain)
    }
}
fn poll<T>(slot: &mut Option<oneshot::Receiver<T>>) -> NativeWritePoll<T> {
    let Some(r) = slot.as_mut() else {
        return NativeWritePoll::AlreadyObserved;
    };
    match r.try_recv() {
        Ok(value) => {
            slot.take();
            NativeWritePoll::Ready(value)
        }
        Err(oneshot::error::TryRecvError::Empty) => NativeWritePoll::Pending,
        Err(oneshot::error::TryRecvError::Closed) => {
            slot.take();
            NativeWritePoll::Lost
        }
    }
}

#[derive(Default)]
struct Hooks {
    #[cfg(test)]
    before_claim: Option<Box<dyn FnOnce() + Send>>,
    #[cfg(test)]
    after_persist: Option<Box<dyn FnOnce() + Send>>,
}
impl Hooks {
    fn before_claim(&mut self) {
        #[cfg(test)]
        if let Some(hook) = self.before_claim.take() {
            hook();
        }
    }
    fn after_persist(&mut self) {
        #[cfg(test)]
        if let Some(hook) = self.after_persist.take() {
            hook();
        }
    }
}

impl WorkspaceWrites {
    pub(crate) fn start_rotating_native_create(
        &self,
        modal: &OwnedModalWrite,
        gesture: Gesture,
        operation: NativeCreate,
        events: Option<Arc<Events>>,
    ) -> ScopedNativeCreate {
        self.start_rotating_inner(modal, gesture, operation, events, Hooks::default())
    }
    fn start_rotating_inner(
        &self,
        modal: &OwnedModalWrite,
        gesture: Gesture,
        operation: NativeCreate,
        events: Option<Arc<Events>>,
        mut hooks: Hooks,
    ) -> ScopedNativeCreate {
        let Some(scope) = modal.start(gesture, &operation) else {
            return ScopedNativeCreate::Rejected;
        };
        let Ok(permit) = Arc::clone(&self.slot).try_acquire_owned() else {
            return ScopedNativeCreate::Busy;
        };
        let location = Arc::clone(&self.location);
        let scope_for_reply = scope.clone();
        let (answer_tx, answer) = oneshot::channel();
        let (drain_tx, drain) = oneshot::channel();
        // Lock ownership belongs to the actual blocking worker, not its
        // asynchronous waiter. A canceled/won't-run join must never release
        // this permit while filesystem publication still runs.
        let worker = tokio::task::spawn_blocking(move || {
            let before = || scope.live();
            let proof = Cell::new(PrimaryReceipt::BeforeAttempt);
            let saved = operation.persist_at_publication(
                &location, before, || {
                    hooks.before_claim();
                    scope.claim_publication()
                },
                || proof.set(PrimaryReceipt::Attempted), || proof.set(PrimaryReceipt::Published),
            );
            // NativeCreate and its physical pin are already consumed and
            // discarded by the real ConfigLocation transaction above.
            hooks.after_persist();
            let outcome = NativeCreateResult::settled(saved, proof.get(), events.as_deref());
            drop(permit);
            (outcome, NativeWriteDrain { gesture })
        });
        tokio::spawn(async move {
            match worker.await {
                Ok((result, receipt)) => {
                    let _ = answer_tx.send(scope_for_reply.outcome_for_live_recipient(result));
                    let _ = drain_tx.send(receipt);
                }
                Err(_) => {
                    // No verified normal join. Never manufacture retirement
                    // from channel closure, join failure or a timeout.
                    let _ = answer_tx.send(NativeCreateResult::Unknown);
                }
            }
        });
        ScopedNativeCreate::Running(NativeWriteJob {
            answer: Some(answer),
            drain: Some(drain),
        })
    }
}

#[cfg(test)]
#[path = "rotation_writer_tests.rs"]
mod fixture;
