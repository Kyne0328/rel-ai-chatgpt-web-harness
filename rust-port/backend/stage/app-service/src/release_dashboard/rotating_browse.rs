//! Development-only selection controller, entry gated by the exact optional
//! installed desktop exec tail and successful RFS1. It owns the document
//! reply link independently of any attached modal. Writes use the closed
//! native scope and exact worker settlement before retired acknowledgement.
use super::{
    arm::Arm,
    browse_bootstrap::BoundDashboard,
    folder_picker_adopt::{ManagedBrowseFds, ManagedPickerFds, PickerReplyIn, PickerRequestOut},
    native_browse_dispatch::{Gesture, NativeBrowse, View},
    native_ui_wire::SaveAction,
    native_ui_wire::{RotatingAction, ServiceLink},
    owned_browse_loop::NativeWriteContext,
    picker_owner::Picker,
    rfm1::{Key, ServiceRotation},
    workspace_write::{
        NativeCreateResult, NativeWriteJob, NativeWritePoll, OwnedModalWrite, ScopedNativeCreate,
    },
};
use std::{
    io,
    num::NonZeroU64,
    os::fd::OwnedFd,
    time::{Duration, Instant},
};
type ModalPicker = Picker<PickerReplyIn, PickerRequestOut>;
type Dispatch = NativeBrowse<PickerReplyIn, PickerRequestOut>;
enum State {
    Hello,
    Waiting,
    Attaching {
        key: Key,
        deadline: Instant,
    },
    Register {
        key: Key,
        picker: ModalPicker,
        deadline: Instant,
    },
    Modal {
        key: Key,
        dispatch: Option<Dispatch>,
        write: OwnedModalWrite,
    },
    Saving {
        key: Key,
        gesture: Gesture,
        write: OwnedModalWrite,
        job: NativeWriteJob,
        deadline: Instant,
        answer: Option<NativeCreateResult>,
        drained: bool,
        retired: bool,
    },
    Saved {
        key: Key,
        deadline: Instant,
    },
    RetireReady {
        key: Key,
    },
}
pub(super) struct RotatingBrowse {
    main: BoundDashboard,
    binding: ServiceLink,
    rotation: ServiceRotation,
    state: Option<State>,
}
fn denied() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
fn view(key: Key) -> View {
    View {
        document: key.document,
        modal: key.modal,
    }
}
impl RotatingBrowse {
    pub(super) fn after_commit(
        main: BoundDashboard,
        initial: ManagedBrowseFds,
        rotation: OwnedFd,
    ) -> io::Result<Self> {
        // Exactly one fresh commit per owned child; one names that private
        // document, never authority selected from external input.
        let ManagedBrowseFds {
            binding,
            arm,
            picker,
            rotation: unused,
        } = initial;
        if unused.is_some() {
            return Err(denied());
        }
        drop((arm, picker));
        let mut prefix = [0; 8];
        getrandom::fill(&mut prefix).map_err(|_| denied())?;
        Ok(Self {
            main,
            binding: ServiceLink::new(binding)?,
            rotation: ServiceRotation::from_committed_owned(rotation, NonZeroU64::MIN, prefix)?,
            state: Some(State::Hello),
        })
    }
    pub(super) fn tick(
        &mut self,
        cookie: Option<([u8; 32], Instant)>,
        now: Instant,
        sink: Option<&NativeWriteContext>,
    ) -> bool {
        self.tick_inner(cookie, now, sink).is_ok()
    }
    fn tick_inner(
        &mut self,
        cookie: Option<([u8; 32], Instant)>,
        now: Instant,
        sink: Option<&NativeWriteContext>,
    ) -> io::Result<()> {
        let verified = self.main.verified(now, cookie).ok_or_else(denied)?;
        let state = self.state.take().ok_or_else(denied)?;
        self.state = Some(match state {
            State::Hello => {
                if !self.binding.rotation_binding_quiet() {
                    return Err(denied());
                }
                if self.rotation.poll_send_hello()? {
                    State::Waiting
                } else {
                    State::Hello
                }
            }
            State::Waiting => {
                if !self.binding.rotation_binding_quiet() {
                    return Err(denied());
                }
                match self.rotation.poll_attach()? {
                    Some(key) => State::Attaching {
                        key,
                        deadline: now + Duration::from_secs(2),
                    },
                    None => State::Waiting,
                }
            }
            State::Attaching { key, deadline } => {
                if now >= deadline || !self.binding.rotation_binding_quiet() {
                    return Err(denied());
                }
                match self.rotation.poll_ack(key)? {
                    Some(ends) => {
                        let (reply, request) =
                            ManagedPickerFds::from_attached_roles(ends.replies, ends.requests)
                                .into_io();
                        let picker =
                            Picker::new(Arm::new(ends.arm, false)?, reply, request, key.generation);
                        State::Register {
                            key,
                            picker,
                            deadline: now + Duration::from_secs(2),
                        }
                    }
                    None => State::Attaching { key, deadline },
                }
            }
            State::Register {
                key,
                mut picker,
                deadline,
            } => {
                self.rotation.idle_check()?;
                if now >= deadline || !picker.registration_idle() {
                    return Err(denied());
                }
                if self.binding.poll_rotated_register(view(key))? {
                    State::Modal {
                        key,
                        dispatch: Some(NativeBrowse::bind(picker, verified, view(key))),
                        write: OwnedModalWrite::for_registered_view(
                            view(key),
                            self.main.owner_observer(),
                        ),
                    }
                } else {
                    State::Register {
                        key,
                        picker,
                        deadline,
                    }
                }
            }
            State::Modal {
                key,
                mut dispatch,
                write,
            } => {
                self.rotation.idle_check()?;
                match self.binding.tick_rotating(
                    &mut dispatch,
                    view(key),
                    Some(verified),
                    now,
                    sink.map(|s| s.cwd.as_path()),
                )? {
                    None if dispatch.as_ref().is_some_and(|p| !p.is_retired()) => State::Modal {
                        key,
                        dispatch,
                        write,
                    },
                    Some(RotatingAction::Retiring(retired))
                        if retired == view(key) && dispatch.is_none() =>
                    {
                        State::RetireReady { key }
                    }
                    Some(RotatingAction::Save(SaveAction::Rejected(gesture))) => {
                        drop(dispatch);
                        self.binding
                            .answer_saved(gesture, NativeCreateResult::ChoiceLost)?;
                        State::Saved {
                            key,
                            deadline: now + Duration::from_secs(8),
                        }
                    }
                    Some(RotatingAction::Save(SaveAction::Write(gesture, operation))) => {
                        drop(dispatch);
                        let sink = sink.ok_or_else(denied)?;
                        match sink.writes.start_rotating_native_create(
                            &write,
                            gesture,
                            operation,
                            sink.events.clone(),
                        ) {
                            ScopedNativeCreate::Running(job) => State::Saving {
                                key,
                                gesture,
                                write,
                                job,
                                deadline: now + Duration::from_secs(8),
                                answer: None,
                                drained: false,
                                retired: false,
                            },
                            blocked => {
                                let result = if matches!(blocked, ScopedNativeCreate::Busy) {
                                    NativeCreateResult::Busy
                                } else {
                                    NativeCreateResult::ChoiceLost
                                };
                                self.binding.answer_saved(gesture, result)?;
                                State::Saved {
                                    key,
                                    deadline: now + Duration::from_secs(8),
                                }
                            }
                        }
                    }
                    _ => return Err(denied()),
                }
            }
            State::Saving {
                key,
                gesture,
                write,
                mut job,
                deadline,
                mut answer,
                mut drained,
                mut retired,
            } => {
                self.rotation.idle_check()?;
                if now >= deadline {
                    return Err(denied());
                }
                if !retired && self.binding.poll_exact_rotation_retire(view(key))? {
                    write.revoke();
                    job.abandon_reply();
                    answer = None;
                    retired = true;
                }
                if !drained {
                    match job.poll_drained() {
                        NativeWritePoll::Ready(receipt) if receipt.gesture() == gesture => {
                            drained = true
                        }
                        NativeWritePoll::Pending => {}
                        _ => return Err(denied()), // loss/deadline is not retirement
                    }
                }
                if !retired && answer.is_none() {
                    match job.poll_reply() {
                        NativeWritePoll::Ready(result) => answer = Some(result),
                        NativeWritePoll::Pending => {}
                        _ => return Err(denied()),
                    }
                }
                if retired && drained {
                    State::RetireReady { key }
                } else if drained
                    && !self.binding.registration_partial()
                    && !retired
                    && answer.is_some()
                {
                    self.binding
                        .answer_saved(gesture, answer.take().ok_or_else(denied)?)?;
                    State::Saved {
                        key,
                        deadline: now + Duration::from_secs(8),
                    }
                } else {
                    State::Saving {
                        key,
                        gesture,
                        write,
                        job,
                        deadline,
                        answer,
                        drained,
                        retired,
                    }
                }
            }
            State::Saved { key, deadline } => {
                self.rotation.idle_check()?;
                if now >= deadline {
                    return Err(denied());
                }
                if self.binding.poll_exact_rotation_retire(view(key))? {
                    State::RetireReady { key }
                } else {
                    State::Saved { key, deadline }
                }
            }
            State::RetireReady { key } => {
                // Entry has dropped all old chooser objects, pins and reply
                // state. A started write needs its exact post-permit receipt
                // before it can reach this state.
                let mut settlement = Ok(());
                if !self.binding.poll_rotation_ack_after_drain(view(key), || {
                    settlement = self.rotation.retired_after_barrier(key);
                    settlement.is_ok()
                })? {
                    return Err(settlement.err().unwrap_or_else(denied));
                }
                State::Waiting
            }
        });
        Ok(())
    }
}
