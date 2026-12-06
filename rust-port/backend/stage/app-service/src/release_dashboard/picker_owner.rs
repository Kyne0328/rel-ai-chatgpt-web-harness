//! Detached UI gesture-to-owned-operation boundary. The only constructor for
//! admitted scope is a future native-owned launcher dispatcher, not HTTP.
//! This code is deliberately unregistered; its tests use disposable pipes.
use super::{
    arm::{Arm, Key},
    folder_add_intent::{AddPickerTicket, AddProjectError, AddProjectIntent, AddProjectPatch},
    folder_approval::{NativeFolderResult, VerifiedDashboardSession},
    folder_picker_channel::{PickerReply, PickerService},
    folder_selection_pin::DirectoryPinnedAdd,
};
use relai_rust::normal_config::{
    dashboard_workspace::DashboardWorkspaceMetadata, picked_directory::PickedDirectory,
};
use std::{
    io::{Read, Write},
    num::NonZeroU64,
    path::Path,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Scope {
    pub owner: VerifiedDashboardSession,
    pub document: NonZeroU64,
    pub modal: NonZeroU64,
}
pub(super) struct Paired {
    pub scope: Scope,
    pub gesture: NonZeroU64,
    pub seen: Instant,
}
pub(super) enum Progress {
    Idle,
    Pending,
    Selected(String),
    Cancelled,
    Retired,
}
enum Phase {
    Idle,
    Arming(Scope, AddPickerTicket, Instant),
    Picking(Scope, AddPickerTicket, Instant),
    Selected(Scope),
    Retired,
}
pub(super) struct Picker<R, W> {
    control: Arm,
    data: PickerService<R, W>,
    approval: DirectoryPinnedAdd,
    generation: [u8; 16],
    last_gesture: u64,
    phase: Phase,
}
impl<R: Read, W: Write> Picker<R, W> {
    pub(super) fn new(control: Arm, reply: R, request: W, generation: [u8; 16]) -> Self {
        Self {
            control,
            data: PickerService::new(reply, request, generation),
            approval: DirectoryPinnedAdd::new(generation),
            generation,
            last_gesture: 0,
            phase: Phase::Idle,
        }
    }
    pub(super) fn registration_idle(&mut self) -> bool {
        // No arm frame or picker data can arrive from the other channels
        // before this modal is associated with the committed document.
        matches!(self.phase, Phase::Idle)
            && self.control.clean().is_ok()
            && self.data.verify_idle().is_ok()
    }

    /// Use only from the already-paired action dispatcher.
    pub(super) fn start(&mut self, proof: Paired, current: Option<Scope>, now: Instant) -> bool {
        if !matches!(self.phase, Phase::Idle | Phase::Selected(_))
            || Some(proof.scope) != current
            || !within(proof.seen, now, 1)
            || proof.gesture.get() <= self.last_gesture
        {
            return false;
        }
        if self.data.verify_idle().is_err() {
            self.close();
            return false;
        }
        let Ok(ticket) = self.approval.begin_add(proof.scope.owner, now) else {
            self.close();
            return false;
        };
        let key = Key {
            generation: self.generation,
            serial: ticket.serial(),
        };
        if self.control.begin_service_offer(key).is_err() {
            self.close();
            return false;
        }
        self.last_gesture = proof.gesture.get();
        self.phase = Phase::Arming(proof.scope, ticket, now);
        true
    }
    pub(super) fn reserved_offer(&self) -> Option<Key> {
        let Phase::Arming(_, ticket, _) = self.phase else {
            return None;
        };
        Some(Key {
            generation: self.generation,
            serial: ticket.serial(),
        })
    }
    pub(super) fn poll(&mut self, current: Option<Scope>, now: Instant) -> Progress {
        if matches!(self.phase, Phase::Retired) {
            return Progress::Retired;
        }
        // Never step the private socket after the eligible modal is retired.
        match self.phase {
            Phase::Arming(s, _, t) if current != Some(s) || !within(t, now, 1) => {
                return self.retire();
            }
            Phase::Picking(s, _, t) if current != Some(s) || !within(t, now, 120) => {
                return self.retire();
            }
            Phase::Selected(s) if current != Some(s) => return self.retire(),
            _ => {}
        }
        let ack = match self.control.step() {
            Ok(a) => a,
            Err(_) => return self.retire(),
        };
        match self.phase {
            Phase::Idle if ack.is_none() => {
                if self.data.verify_idle().is_err() {
                    return self.retire();
                }
                Progress::Idle
            }
            Phase::Selected(scope) if ack.is_none() && current == Some(scope) => {
                self.approval.expire(now);
                if self.data.verify_idle().is_err() {
                    return self.retire();
                }
                Progress::Idle
            }
            Phase::Arming(scope, ticket, started)
                if current == Some(scope) && within(started, now, 1) =>
            {
                if self.data.verify_idle().is_err() {
                    return self.retire();
                }
                if let Some(ack) = ack {
                    if ack
                        != (Key {
                            generation: self.generation,
                            serial: ticket.serial(),
                        })
                        || self.data.request_pick(ack.serial).is_err()
                        || self.data.flush_request().is_err()
                    {
                        return self.retire();
                    }
                    self.phase = Phase::Picking(scope, ticket, now);
                }
                Progress::Pending
            }
            Phase::Picking(scope, ticket, started)
                if ack.is_none() && current == Some(scope) && within(started, now, 120) =>
            {
                match self.data.flush_request() {
                    Ok(true) => {}
                    Ok(false) => return Progress::Pending,
                    Err(_) => return self.retire(),
                }
                let choice = match self.data.poll_reply() {
                    Ok(None) => return Progress::Pending,
                    Ok(Some(v)) => v,
                    Err(_) => return self.retire(),
                };
                let native = match &choice {
                    PickerReply::Cancelled => NativeFolderResult::Cancelled,
                    PickerReply::Selected(p) => NativeFolderResult::Accepted(Path::new(p)),
                };
                self.phase = Phase::Idle;
                match self
                    .approval
                    .complete_from_private_picker(ticket, scope.owner, native, now)
                {
                    Ok(Some(p)) => {
                        self.phase = Phase::Selected(scope);
                        Progress::Selected(p)
                    }
                    _ => Progress::Cancelled,
                }
            }
            _ => self.retire(),
        }
    }
    pub(super) fn pinned_for_alias(&mut self, now: Instant) -> Option<String> {
        self.approval.current_pinned_path(now).map(str::to_owned)
    }

    pub(super) fn take_create(
        &mut self,
        scope: Option<Scope>,
        intent: AddProjectIntent,
        old: &[DashboardWorkspaceMetadata],
        cwd: &Path,
        now: Instant,
    ) -> Result<(AddProjectPatch, PickedDirectory), AddProjectError> {
        let Phase::Selected(expected) = self.phase else {
            return Err(AddProjectError::NoCurrentChoice);
        };
        if scope != Some(expected) {
            return Err(AddProjectError::NoCurrentChoice);
        }
        if !matches!(self.poll(scope, now), Progress::Idle) {
            return Err(AddProjectError::NoCurrentChoice);
        }
        let grant = self
            .approval
            .take_current(intent, expected.owner, old, cwd, now);
        if grant.is_ok() {
            self.phase = Phase::Idle;
        }
        grant
    }
    pub(super) fn close(&mut self) {
        self.control.close();
        self.data.close();
        self.approval.revoke();
        self.phase = Phase::Retired;
    }
    fn retire(&mut self) -> Progress {
        self.close();
        Progress::Retired
    }
}
fn within(a: Instant, b: Instant, sec: u64) -> bool {
    b.checked_duration_since(a)
        .is_some_and(|d| d < Duration::from_secs(sec))
}
