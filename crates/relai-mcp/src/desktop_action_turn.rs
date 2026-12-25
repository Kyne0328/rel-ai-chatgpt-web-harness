//! One native desktop effect in a live, already authenticated owner turn.
//!
//! This is not a wire protocol or another approval store. Only the in-process
//! queue owner can supply `current`: it must re-admit the principal, workspace,
//! Work, session, approval, lock and retained target/member as applicable, and
//! return the very same immutable request while that grant is live. Replacement
//! (even with the same labels), Stop and revocation must retire that request.
//! A PID, process path, nonce or deserialized "approved" bit is not a grant.
use std::{
    cell::{Cell, RefCell},
    time::Instant,
};

const UNAVAILABLE: &str = "NATIVE_DESKTOP_TURN_UNAVAILABLE";
const EXPIRED: &str = "NATIVE_DESKTOP_TURN_EXPIRED";
type Result<T> = std::result::Result<T, &'static str>;
type Check<'a> = &'a mut dyn FnMut() -> Result<()>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DesktopAction {
    AppTargets, // private metadata only; cannot issue a visual or input turn
    ClipboardRead,
    ClipboardWrite,
    Observe,
    Screenshot,
    WaitForChange,
    WaitForStable,
    Activate,
    SetValue,
    Move,
    Click,
    DoubleClick,
    RightClick,
    Drag,
    Scroll,
    Type,
    Key,
    Hotkey,
}

impl DesktopAction {
    // A lost acknowledgement after the commit boundary is not a clean denial.
    // Never release stale observations or ask the caller to replay a mutation.
    fn failure(self, dispatched: bool, reason: &'static str) -> &'static str {
        if !dispatched {
            return reason;
        }
        match self {
            Self::AppTargets
            | Self::ClipboardRead
            | Self::Observe
            | Self::Screenshot
            | Self::WaitForChange
            | Self::WaitForStable => reason,
            Self::ClipboardWrite => "CLIPBOARD_WRITE_OUTCOME_UNKNOWN",
            Self::Activate
            | Self::SetValue
            | Self::Move
            | Self::Click
            | Self::DoubleClick
            | Self::RightClick
            | Self::Drag
            | Self::Scroll
            | Self::Type
            | Self::Key
            | Self::Hotkey => "COMPUTER_INPUT_OUTCOME_UNKNOWN",
        }
    }
}

/// Single-use even on early refusal, unwind or repeated calls through &self.
/// T is the owner's immutable effect payload, including any resolved identity
/// and retained observation. Never select a new target after this is issued.
pub(crate) struct Request<'a, T> {
    action: DesktopAction,
    workspace: &'a str,
    payload: T,
    deadline: Instant,
    used: Cell<bool>,
}

impl<'a, T> Request<'a, T> {
    pub(crate) fn new(
        action: DesktopAction,
        workspace: &'a str,
        payload: T,
        deadline: Instant,
    ) -> Self {
        Self {
            action,
            workspace,
            payload,
            deadline,
            used: Cell::new(false),
        }
    }

    fn claim(&self) -> Result<()> {
        if self.used.replace(true) || self.workspace.trim().is_empty() {
            return Err(UNAVAILABLE);
        }
        self.timely()
    }

    fn timely(&self) -> Result<()> {
        (Instant::now() < self.deadline)
            .then_some(())
            .ok_or(EXPIRED)
    }

    #[cfg(windows)]
    pub(crate) fn run<'r, R>(
        &'r self,
        profile: &relai_config_domain::ConfigLocation,
        current: &mut dyn FnMut() -> Result<&'r Self>,
        started: Check<'_>,
        effect: impl FnOnce(DesktopAction, &T, Check<'_>, Check<'_>) -> Result<R>,
    ) -> Result<R> {
        self.claim()?;
        let dispatched = Cell::new(false);
        profile
            .with_verified_computer_control(self.workspace, |verify| {
                self.run_held(
                    &dispatched,
                    &|| verify().map_err(|_| UNAVAILABLE),
                    current,
                    started,
                    effect,
                )
            })
            .map_err(|_| self.action.failure(dispatched.get(), UNAVAILABLE))?
    }

    fn run_held<'r, R>(
        &'r self,
        dispatched: &Cell<bool>,
        profile: &dyn Fn() -> Result<()>,
        current: &mut dyn FnMut() -> Result<&'r Self>,
        started: Check<'_>,
        effect: impl FnOnce(DesktopAction, &T, Check<'_>, Check<'_>) -> Result<R>,
    ) -> Result<R> {
        let current = RefCell::new(current);
        // A failed recheck permanently closes the turn, even if the operating
        // system adapter later reports success or the grant is re-created.
        let failed = Cell::new(None);
        let fail = |reason| {
            failed.set(Some(reason));
            reason
        };
        let check = || {
            if let Some(reason) = failed.get() {
                return Err(reason);
            }
            self.timely().map_err(fail)?;
            profile().map_err(fail)?;
            let active = current.borrow_mut()().map_err(fail)?;
            if !std::ptr::eq(self, active) {
                return Err(fail(UNAVAILABLE));
            }
            // Live queue re-admission may block while the local setting changes.
            profile().map_err(fail)?;
            self.timely().map_err(fail)
        };
        check()?;
        let mut before_effect = || {
            if dispatched.get() {
                return Err(fail(UNAVAILABLE));
            }
            check()?;
            started().map_err(fail)?;
            // The lease acknowledgement can block. Do not enter the native
            // operation if Stop, policy replacement or expiry won that race.
            check()?;
            dispatched.set(true);
            Ok(())
        };
        let result = effect(self.action, &self.payload, &mut before_effect, &mut || {
            check()
        });
        result
            .and_then(|value| {
                if !dispatched.get() {
                    return Err(UNAVAILABLE);
                }
                check()?;
                Ok(value)
            })
            .map_err(|reason| self.action.failure(dispatched.get(), reason))
    }
}

#[cfg(test)]
mod tests {
    use super::{DesktopAction::*, *};
    use std::time::Duration;

    type Inert = Request<'static, &'static str>;

    fn request(action: DesktopAction) -> Inert {
        Request::new(
            action,
            "fixture",
            "held argument",
            Instant::now() + Duration::from_secs(60),
        )
    }

    fn attempt<'r>(
        request: &'r Inert,
        current: &mut dyn FnMut() -> Result<&'r Inert>,
        started: Check<'_>,
        effect: impl FnOnce(DesktopAction, &&str, Check<'_>, Check<'_>) -> Result<&'static str>,
    ) -> Result<&'static str> {
        request.claim()?;
        request.run_held(&Cell::new(false), &|| Ok(()), current, started, effect)
    }

    #[test]
    fn exact_one_start_and_no_replay_of_a_completed_turn() {
        let req = request(Observe);
        let starts = Cell::new(0);
        let result = attempt(
            &req,
            &mut || Ok(&req),
            &mut || {
                starts.set(starts.get() + 1);
                Ok(())
            },
            |action, payload, before, recheck| {
                assert_eq!((action, *payload), (Observe, "held argument"));
                recheck()?;
                assert_eq!(starts.get(), 0);
                before()?;
                assert_eq!(starts.get(), 1);
                recheck()?;
                Ok("observed")
            },
        );
        assert_eq!(result, Ok("observed"));
        assert_eq!(
            attempt(
                &req,
                &mut || panic!(),
                &mut || panic!(),
                |_, _, _, _| panic!()
            ),
            Err(UNAVAILABLE)
        );
    }

    #[test]
    fn same_fields_different_owner_request_is_not_authority() {
        let req = request(Activate);
        let other = Request::new(req.action, req.workspace, req.payload, req.deadline);
        assert_eq!(
            attempt(
                &req,
                &mut || Ok(&other),
                &mut || panic!(),
                |_, _, _, _| panic!()
            ),
            Err(UNAVAILABLE)
        );
        // A later approval, or reuse following an initial refusal, cannot revive it.
        assert_eq!(
            attempt(
                &req,
                &mut || Ok(&req),
                &mut || panic!(),
                |_, _, _, _| panic!()
            ),
            Err(UNAVAILABLE)
        );
    }

    #[test]
    fn stop_while_waiting_for_dispatch_never_enters_the_effect() {
        for during_start in [false, true] {
            let req = request(ClipboardWrite);
            let stopped = Cell::new(false);
            let result = attempt(
                &req,
                &mut || {
                    if stopped.get() {
                        Err("stopped")
                    } else {
                        Ok(&req)
                    }
                },
                &mut || {
                    assert!(during_start);
                    stopped.set(true);
                    Ok(())
                },
                |_, _, before, _| {
                    if !during_start {
                        stopped.set(true);
                    }
                    before()?;
                    panic!("must not dispatch")
                },
            );
            assert_eq!(result, Err("stopped"));
            assert_eq!(req.claim(), Err(UNAVAILABLE));
        }
    }

    #[test]
    fn stale_profile_never_discloses_a_read_and_never_invites_a_write_retry() {
        for (action, code) in [
            (ClipboardRead, "replaced"),
            (ClipboardWrite, "CLIPBOARD_WRITE_OUTCOME_UNKNOWN"),
            (SetValue, "COMPUTER_INPUT_OUTCOME_UNKNOWN"),
        ] {
            let req = request(action);
            req.claim().unwrap();
            let replaced = Cell::new(false);
            let result = req.run_held(
                &Cell::new(false),
                &|| {
                    if replaced.get() {
                        Err("replaced")
                    } else {
                        Ok(())
                    }
                },
                &mut || Ok(&req),
                &mut || Ok(()),
                |_, _, before, _| {
                    before()?;
                    replaced.set(true);
                    Ok("must not disclose")
                },
            );
            assert_eq!(result, Err(code));
            assert_eq!(req.claim(), Err(UNAVAILABLE));
        }
    }

    #[test]
    fn policy_replaced_during_owner_recheck_stops_before_mutation() {
        let req = request(ClipboardWrite);
        req.claim().unwrap();
        let replaced = Cell::new(false);
        let awaiting_effect = Cell::new(false);
        let result: Result<()> = req.run_held(
            &Cell::new(false),
            &|| {
                if replaced.get() {
                    Err("replaced")
                } else {
                    Ok(())
                }
            },
            &mut || {
                replaced.set(awaiting_effect.get());
                Ok(&req)
            },
            &mut || {
                awaiting_effect.set(true);
                Ok(())
            },
            |_, _, before, _| {
                before()?;
                panic!("profile changed while the owner re-admitted the request")
            },
        );
        assert_eq!(result, Err("replaced"));
    }

    #[test]
    fn swallowed_start_and_recheck_failures_stay_closed() {
        for mode in ["omitted", "duplicate", "lost", "lease refused"] {
            let req = request(Screenshot);
            let lost = Cell::new(false);
            let result = attempt(
                &req,
                &mut || {
                    if lost.get() { Err("revoked") } else { Ok(&req) }
                },
                &mut || {
                    if mode == "lease refused" {
                        Err("not admitted")
                    } else {
                        Ok(())
                    }
                },
                |_, _, before, recheck| {
                    match mode {
                        "omitted" => (),
                        "duplicate" => {
                            before()?;
                            assert!(before().is_err());
                        }
                        "lost" => {
                            before()?;
                            lost.set(true);
                            assert!(recheck().is_err());
                            lost.set(false);
                        }
                        "lease refused" => {
                            assert!(before().is_err());
                            assert!(before().is_err());
                        }
                        _ => unreachable!(),
                    }
                    Ok("must not disclose")
                },
            );
            assert!(result.is_err(), "{mode}");
        }
    }

    #[test]
    fn expired_or_empty_workspace_never_reaches_observation() {
        for req in [
            Request::new(
                ClipboardRead,
                "",
                "payload",
                Instant::now() + Duration::from_secs(2),
            ),
            Request::new(ClipboardRead, "alias", "payload", Instant::now()),
        ] {
            assert!(
                attempt(
                    &req,
                    &mut || panic!(),
                    &mut || panic!(),
                    |_, _, _, _| panic!()
                )
                .is_err()
            );
            assert_eq!(req.claim(), Err(UNAVAILABLE));
        }
    }

    #[test]
    fn all_input_outcomes_fenced_after_dispatch() {
        for action in [
            Activate,
            SetValue,
            Move,
            Click,
            DoubleClick,
            RightClick,
            Drag,
            Scroll,
            Type,
            Key,
            Hotkey,
        ] {
            let req = request(action);
            let result = attempt(&req, &mut || Ok(&req), &mut || Ok(()), |_, _, before, _| {
                before()?;
                Err("lost reply")
            });
            assert_eq!(result, Err("COMPUTER_INPUT_OUTCOME_UNKNOWN"));
        }
        for action in [
            Observe,
            Screenshot,
            WaitForChange,
            WaitForStable,
            ClipboardRead,
        ] {
            let req = request(action);
            let result = attempt(&req, &mut || Ok(&req), &mut || Ok(()), |_, _, before, _| {
                before()?;
                Err("lost reply")
            });
            assert_eq!(result, Err("lost reply"));
        }
    }
}
