//! Owned Linux Browse dispatch: exact committed desktop response first,
//! separately registered native modal second, a fresh trusted gesture third.
//! No HTTP selector, browser result queue, route grant or Save registration.
use super::{
    arm::Arm,
    browse_bootstrap::BoundDashboard,
    folder_picker_adopt::{ManagedBrowseFds, PickerReplyIn, PickerRequestOut},
    native_browse_dispatch::{Gesture,NativeBrowse},
    native_ui_wire::{SaveAction,ServiceLink},
    workspace_write::{NativeCreateResult,StartNativeCreate,WorkspaceWrites},
    events::Events,
    picker_owner::Picker,
};
use std::{path::PathBuf,sync::Arc,time::{Duration,Instant}};
use tokio::sync::oneshot;

enum Mode {
    AwaitView {
        picker: Option<Picker<PickerReplyIn, PickerRequestOut>>,
        partial: Option<Instant>,
    },
    Dispatch(NativeBrowse<PickerReplyIn, PickerRequestOut>),
    Saving {gesture:Gesture, until:Instant, result:oneshot::Receiver<NativeCreateResult>},
}

pub(super) struct NativeWriteContext {
    pub(super) writes: WorkspaceWrites,
    pub(super) events: Option<Arc<Events>>,
    pub(super) cwd: PathBuf,
}

pub(super) struct OwnedBrowse {
    main: BoundDashboard,
    link: ServiceLink,
    mode: Mode,
}

impl OwnedBrowse {
    pub(super) fn after_commit(main: BoundDashboard, pipes: ManagedBrowseFds) -> Option<Self> {
        let (input, output) = pipes.picker.into_io();
        let mut generation = [0; 16];
        getrandom::fill(&mut generation).ok()?;
        if generation == [0; 16] {
            return None;
        }
        let arm = Arm::new(pipes.arm, false).ok()?;
        let link = ServiceLink::new(pipes.binding).ok()?;
        Some(Self {
            main,
            link,
            mode: Mode::AwaitView {
                picker: Some(Picker::new(arm, input, output, generation)),
                partial: None,
            },
        })
    }

    pub(super) fn tick(&mut self, cookie:Option<([u8;32],Instant)>, now:Instant, sink:Option<&NativeWriteContext>) -> bool {
        let Some(verified) = self.main.verified(now, cookie) else {
            return false;
        };
        match &mut self.mode {
            Mode::AwaitView { picker, partial } => {
                let Some(p) = picker.as_mut() else {
                    return false;
                };
                if !p.registration_idle() {
                    return false;
                }
                if partial.is_some_and(|first| {
                    now.checked_duration_since(first)
                        .is_none_or(|age| age >= Duration::from_secs(2))
                }) {
                    return false;
                }
                match self.link.register_once() {
                    Err(_) => false,
                    Ok(None) => {
                        if self.link.registration_partial() {
                            partial.get_or_insert(now);
                        }
                        true
                    }
                    Ok(Some(view)) => {
                        self.mode = Mode::Dispatch(NativeBrowse::bind(
                            picker.take().expect("once"),
                            verified,
                            view,
                        ));
                        true
                    }
                }
            }
            Mode::Dispatch(dispatch) => {
                let request = self.link.tick_owned(dispatch,Some(verified),now,sink.map(|s|s.cwd.as_path()));
                match request {
                    Err(_) => false,
                    Ok(None) => !dispatch.is_retired(),
                    Ok(Some(SaveAction::Rejected(gesture))) => {
                        let _=self.link.answer_saved(gesture,NativeCreateResult::ChoiceLost);
                        false
                    }
                    Ok(Some(SaveAction::Write(gesture,op))) => {
                        let Some(sink)=sink else {return false;};
                        match sink.writes.start_native_create(op,sink.events.clone(),self.main.owner_observer()) {
                            StartNativeCreate::Busy => {
                                let _=self.link.answer_saved(gesture,NativeCreateResult::Busy);
                                false
                            }
                            StartNativeCreate::Running(result) => {
                                self.mode=Mode::Saving {gesture,until:now+Duration::from_secs(5),result};
                                true
                            }
                        }
                    }
                }
            },
            Mode::Saving {gesture,until,result} => {
                if !self.link.save_peer_alive().unwrap_or(false) {
                    return false;
                }
                let disposition=match result.try_recv() {
                    Ok(v)=>v,
                    Err(oneshot::error::TryRecvError::Empty) if now<*until=>return true,
                    Err(_)=>NativeCreateResult::Unknown,
                };
                let _=self.link.answer_saved(*gesture,disposition);
                false
            }
        }
    }
}
