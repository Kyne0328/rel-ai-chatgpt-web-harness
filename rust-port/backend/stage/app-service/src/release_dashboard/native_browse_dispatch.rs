//! Service-side browser-independent owner dispatch, for the existing Add
//! Project flow. No plain HTTP request, browser token, string command or
//! source pathname can start a native chooser from this module.
//!
//! Outer integration MUST obtain the session anchor from its managed
//! Dashboard's consumed bootstrap, and the view events from the checked
//! adjacent owned host. This module does not register listeners or mounts.
use super::{
    arm::Key,
    folder_add_intent::{AddProjectError, AddProjectIntent, AddProjectPatch},
    folder_approval::VerifiedDashboardSession,
    picker_owner::{Paired, Picker, Progress, Scope},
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

pub(super) struct NativeCreate {
    gesture: Gesture,
    request: relai_rust::normal_config::dashboard_workspace::DashboardWorkspaceUpsert,
    selected: PickedDirectory,
}
impl NativeCreate {
    // This concrete type cannot be fabricated from a renderer object or
    // matched merely to a cookie. A write consumes it once.
    pub(super) fn persist(self, location: &relai_rust::normal_config::ConfigLocation)
        -> Result<
            relai_rust::normal_config::dashboard_workspace::DashboardWorkspaceSaved,
            relai_rust::normal_config::dashboard_workspace::DashboardWorkspaceError,
        > {
        self.persist_while(location, || true, || {}, || {})
    }
    #[allow(dead_code)]
    pub(super) fn gesture(&self) -> Gesture { self.gesture }

    #[allow(dead_code)]
    pub(super) fn persist_at_publication(self, location: &relai_rust::normal_config::ConfigLocation,
        can_start: impl FnOnce() -> bool, claim: impl FnOnce() -> bool,
        primary_attempted: impl FnOnce(), primary_published: impl FnOnce())
        -> Result<relai_rust::normal_config::dashboard_workspace::DashboardWorkspaceSaved,
                  relai_rust::normal_config::dashboard_workspace::DashboardWorkspaceError> {
        location.dashboard_workspace_create_pinned_at_publication(
            &self.request, self.selected, can_start, claim, primary_attempted, primary_published,
        )
    }

    pub(super) fn persist_while(self,location:&relai_rust::normal_config::ConfigLocation,
        owner_current:impl Fn()->bool, primary_attempted:impl FnOnce(), primary_published:impl FnOnce())
        -> Result<relai_rust::normal_config::dashboard_workspace::DashboardWorkspaceSaved,
                  relai_rust::normal_config::dashboard_workspace::DashboardWorkspaceError> {
        location.dashboard_workspace_create_pinned_while_observing(
            &self.request, self.selected, owner_current, primary_attempted, primary_published,
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct View {
    pub document: NonZeroU64,
    pub modal: NonZeroU64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Gesture {
    pub view: View,
    pub sequence: NonZeroU64,
}
#[derive(Clone, Copy, Eq, PartialEq)]
struct Waiting {
    gesture: Gesture,
    scope: Scope,
}
pub(super) enum Answer {
    Selected { request: Gesture, path: String },
    Cancelled { request: Gesture },
}
impl Answer {
    /// Only for the matching private launcher response. These are the
    /// existing fields consumed by Create's picker handler. No grant or
    /// credential, and no fabricated project-type metadata. This is not a
    /// replacement preflight response for ordinary HTTP.
    pub(super) fn to_stock_json(&self) -> serde_json::Value {
        use serde_json::json;
        match self {
            Self::Selected { path, .. } => json!({"ok":true,"path":path}),
            Self::Cancelled { .. } => json!({"ok":false,"canceled":true}),
        }
    }
    pub(super) fn request(&self) -> Gesture {
        match self {
            Self::Selected { request, .. } | Self::Cancelled { request } => *request,
        }
    }
}
#[derive(Clone, Copy)]
struct SaveWitness {
    scope: Scope,
    seen: Instant,
}
pub(super) struct NativeBrowse<R, W> {
    picker: Picker<R, W>,
    /// Typed digest exists only in service; never transferred to native/JS.
    anchor: VerifiedDashboardSession,
    view: Option<View>,
    waiting: Option<Waiting>,
    selected: Option<Waiting>,
    save: Option<SaveWitness>,
    last_gesture: u64,
    retired: bool,
}

impl<R: Read, W: Write> NativeBrowse<R, W> {
    /// In product, construction belongs exclusively to the privately bound
    /// listener. Verify the native launch and active consumed Dashboard
    /// session together before creating any dispatcher or owned modal.
    pub(super) fn bind(
        picker: Picker<R, W>,
        authenticated_native_dashboard: VerifiedDashboardSession,
        view: View,
    ) -> Self {
        Self {
            picker,
            anchor: authenticated_native_dashboard,
            view: Some(view),
            waiting: None,
            selected: None,
            save: None,
            last_gesture: 0,
            retired: false,
        }
    }

    /// Use only after real current top-frame native input verification.
    /// The private host supplies a path-free identified modal/gesture. Keep
    /// replay resistance even when the pending request is refused.
    pub(super) fn begin_browse(
        &mut self,
        gesture: Gesture,
        verified_now: Option<VerifiedDashboardSession>,
        now: Instant,
    ) -> bool {
        if self.retired
            || self.view != Some(gesture.view)
            || gesture.sequence.get() <= self.last_gesture
        {
            return false;
        }
        let Some(scope) = self.current_scope(verified_now) else {
            self.retire();
            return false;
        };
        self.last_gesture = gesture.sequence.get();
        if self.waiting.is_some() {
            return false;
        }
        self.selected = None;
        self.save = None;
        if !self.picker.start(
            Paired {
                scope,
                gesture: gesture.sequence,
                seen: now,
            },
            Some(scope),
            now,
        ) {
            return false;
        }
        self.waiting = Some(Waiting { gesture, scope });
        true
    }

    pub(super) fn pending_arm(&self) -> Option<(Gesture, Key)> {
        Some((self.waiting?.gesture, self.picker.reserved_offer()?))
    }

    /// Scope visibility and the verified current session are *live* inputs.
    /// On loss, settle at most once, without requiring a GTK callback.
    pub(super) fn poll(
        &mut self,
        verified_now: Option<VerifiedDashboardSession>,
        now: Instant,
    ) -> Option<Answer> {
        if self.retired {
            return self.settle_cancelled();
        }
        let Some(scope) = self.current_scope(verified_now) else {
            self.retire();
            return self.settle_cancelled();
        };
        match self.picker.poll(Some(scope), now) {
            Progress::Pending => None,
            Progress::Idle if self.waiting.is_none() => None,
            Progress::Selected(path) => {
                let Some(wait) = self.waiting.take() else {
                    self.retire();
                    return None;
                };
                if wait.scope != scope {
                    self.retire();
                    return Some(Answer::Cancelled {
                        request: wait.gesture,
                    });
                }
                self.selected = Some(wait);
                Some(Answer::Selected {
                    request: wait.gesture,
                    path,
                })
            }
            Progress::Cancelled => self.settle_cancelled(),
            Progress::Idle | Progress::Retired => {
                self.retire();
                self.settle_cancelled()
            }
        }
    }

    /// A different modal's late retirement must not close the current view.
    pub(super) fn retire_view(&mut self, view: View) -> Option<Answer> {
        if self.view == Some(view) {
            self.retire();
            self.settle_cancelled()
        } else {
            None
        }
    }
    /// Current real owner chose Create project. Only a path-free native
    /// trusted submit event from the selected exact modal can arm this.
    /// The service owns the selected source and the save witness, not MAIN.
    pub(super) fn arm_save(
        &mut self,
        gesture: Gesture,
        verified_now: Option<VerifiedDashboardSession>,
        now: Instant,
    ) -> bool {
        if self.retired
            || self.view != Some(gesture.view)
            || gesture.sequence.get() <= self.last_gesture
            || self.waiting.is_some()
            || self.save.is_some()
        {
            return false;
        }
        let Some(scope) = self.current_scope(verified_now) else {
            self.retire();
            return false;
        };
        let Some(selected) = self.selected else {
            return false;
        };
        if scope != selected.scope {
            return false;
        }
        self.last_gesture = gesture.sequence.get();
        self.save = Some(SaveWitness { scope, seen: now });
        true
    }

    /// Deliver only the real scoped submit, after the outer dispatcher binds
    /// that exact submit to the native action, not the next plain POST.
    /// Route wiring is deliberately absent. The verified owner cookie alone
    /// is not enough. Order teardown and operation transfer in the owner
    /// loop and consume the returned guard directly in the locked writer.
    pub(super) fn take_save(
        &mut self,
        owner: VerifiedDashboardSession,
        request: AddProjectIntent,
        previous: &[DashboardWorkspaceMetadata],
        cwd: &Path,
        now: Instant,
    ) -> Result<(AddProjectPatch, PickedDirectory), AddProjectError> {
        let Some(scope) = self.current_scope(Some(owner)) else {
            return Err(AddProjectError::NoCurrentChoice);
        };
        let Some(witness) = self.save.take() else {
            return Err(AddProjectError::NoCurrentChoice);
        };
        // Save dispatch is deliberately short: the real request was paired
        // with this just-observed submit. No alias/path grant backchannels.
        if scope != witness.scope
            || !now
                .checked_duration_since(witness.seen)
                .is_some_and(|d| d < Duration::from_secs(2))
        {
            self.retire();
            return Err(AddProjectError::NoCurrentChoice);
        }
        let result = self
            .picker
            .take_create(Some(scope), request, previous, cwd, now);
        // Any accepted Save action settles permission whether the subsequent
        // configuration write is accepted or fails; do not allow another one.
        self.retire();
        result
    }
    // A Save is independent of the ordinary HTTP submit endpoint. No renderer
    // path can be supplied to this method: only the retained exact chooser
    // result may feed the existing closed single-source config transaction.
    pub(super) fn take_save_alias(
        &mut self,
        gesture: Gesture,
        live: VerifiedDashboardSession,
        alias: &str,
        cwd: &Path,
        now: Instant,
    ) -> Result<NativeCreate, AddProjectError> {
        if !self.arm_save(gesture, Some(live), now) {
            return Err(AddProjectError::NoCurrentChoice);
        }
        let checked = self.picker.pinned_for_alias(now)
            .ok_or(AddProjectError::NoCurrentChoice)
            .and_then(|path| AddProjectIntent::from_owned_selection(alias, &path));
        let (intent, request) = match checked {
            Ok(pair)=>pair,
            Err(err)=>{self.retire();return Err(err);}
        };
        // Defer conflict lookup to the authoritative ConfigLocation lock.
        // A separately read list could go stale before file publication.
        let (_, selected) = self.take_save(live, intent, &[], cwd, now)?;
        Ok(NativeCreate { gesture, request, selected })
    }

    pub(super) fn is_retired(&self) -> bool {
        self.retired
    }

    /// Managed shutdown, modal/window/display loss or bootstrap invalidation.
    pub(super) fn retire(&mut self) {
        self.picker.close();
        self.view = None;
        self.selected = None;
        self.save = None;
        self.retired = true;
    }
    fn settle_cancelled(&mut self) -> Option<Answer> {
        self.waiting
            .take()
            .map(|p| Answer::Cancelled { request: p.gesture })
    }
    fn current_scope(&self, current: Option<VerifiedDashboardSession>) -> Option<Scope> {
        if self.retired || current != Some(self.anchor) {
            return None;
        }
        self.view.map(|View { document, modal }| Scope {
            owner: self.anchor,
            document,
            modal,
        })
    }
}
