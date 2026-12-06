//! Correlate the one-use native Dashboard response and a later verified
//! top-level WebKit commit. A response marker is not a session credential,
//! gesture, path, or chooser grant. There is not yet a consuming dispatcher.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

pub(super) const RESPONSE_MARKER: &str = "x-relai-native-document";
const COMMIT_WINDOW: Duration = Duration::from_secs(20);

/// Service observer; callers cannot create or restore ownership.
#[derive(Clone)]
pub(super) struct PeerLease(Arc<Life>);
struct Life { live: AtomicBool, committed_setup_cookie: Mutex<Option<[u8;32]>> }
impl PeerLease {
    pub(super) fn owns_setup_session(&self, now: Instant, current: Option<([u8;32], Instant)>) -> bool {
        self.live() && self.0.committed_setup_cookie.lock().ok().is_some_and(|set|
            set.as_ref().is_some_and(|digest| check_session(now,current,digest)))
    }
    pub(super) fn live(&self) -> bool {
        self.0.live.load(Ordering::Acquire)
    }
}

/// Owned by the exact admitted dormant native descriptor set.
pub(super) struct OwnedPeerLease(Arc<Life>);
impl OwnedPeerLease {
    pub(super) fn new() -> Self {
        Self(Arc::new(Life { live: AtomicBool::new(true), committed_setup_cookie: Mutex::new(None) }))
    }
    pub(super) fn observer(&self) -> PeerLease {
        PeerLease(Arc::clone(&self.0))
    }
}
impl Drop for OwnedPeerLease {
    fn drop(&mut self) {
        self.0.live.store(false, Ordering::Release);
    }
}

// Type deliberately contains no cookie text, URL, path, or generic grant.
// Only this admitted state module can construct it.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) struct BoundDashboard {
    lease: PeerLease,
    session_digest: [u8; 32],
}
#[cfg_attr(not(test), allow(dead_code))]
impl BoundDashboard {
    pub(super) fn publish_setup_binding(&self) {
        if let Ok(mut cookie) = self.lease.0.committed_setup_cookie.lock() {
            *cookie = Some(self.session_digest);
        }
    }
    pub(super) fn owner_observer(&self)->PeerLease { self.lease.clone() }

    pub(super) fn current(&self, now: Instant, live_cookie: Option<([u8; 32], Instant)>) -> bool {
        self.lease.live() && check_session(now, live_cookie, &self.session_digest)
    }

    pub(super) fn verified(&self, now: Instant, live_cookie: Option<([u8; 32], Instant)>)
        -> Option<super::folder_approval::VerifiedDashboardSession> {
        self.current(now, live_cookie).then(|| {
            super::folder_approval::VerifiedDashboardSession::from_verified_digest(self.session_digest)
        })
    }
}

/// Private evidence for the stock local service status only. Waiting is never
/// a current owner proof, actionable state, or renderer credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ListenerEvidence {
    Absent,
    AwaitingCommit,
    Committed,
}

struct Pending {
    marker_digest: [u8; 32],
    session_digest: [u8; 32],
    opened: Instant,
}
pub(super) struct BootstrapAnchor {
    lease: PeerLease,
    pending: Option<Pending>,
    seen: bool,
}
impl BootstrapAnchor {
    pub(super) fn new(lease: PeerLease) -> Self {
        Self {
            lease,
            pending: None,
            seen: false,
        }
    }

    /// After the ordinary one-use authenticator returns a freshly issued
    /// cookie and the admitted HTML response is successful. Must not be called
    /// on cookie reuse. Raw URI spelling matches the installed desktop code.
    pub(super) fn issue(
        &mut self,
        query: Option<&str>,
        now: Instant,
        session_digest: [u8; 32],
    ) -> Option<String> {
        if self.seen || !self.lease.live() {
            return None;
        }
        // A bootstrap spent on a different Dashboard surface does not become
        // a native candidate on a later visit, even with that same cookie.
        self.seen = true;
        if !exact_native_query(query) {
            return None;
        }
        let raw = super::secret::<24>().ok()?;
        self.pending = Some(Pending {
            marker_digest: super::digest(&raw),
            session_digest,
            opened: now,
        });
        Some(raw)
    }

    pub(super) fn commit_window_open(&self, now: Instant) -> bool {
        self.lease.live() && self.pending.as_ref().is_some_and(|pending|
            live_age(now, pending.opened, COMMIT_WINDOW))
    }

    pub(super) fn listener_evidence(
        &self,
        now: Instant,
        cookie: Option<([u8;32], Instant)>,
    ) -> ListenerEvidence {
        if self.lease.owns_setup_session(now, cookie) {
            return ListenerEvidence::Committed;
        }
        if self.commit_window_open(now) && self.pending.as_ref().is_some_and(|pending| {
            check_session(now, cookie, &pending.session_digest)
        }) {
            ListenerEvidence::AwaitingCommit
        } else {
            ListenerEvidence::Absent
        }
    }

    /// The private caller is the verified adjacent host's private protocol
    /// during its currently admitted top-level main-resource commit. Frames
    /// from ordinary HTTP, tabs or renderer WebKit messages cannot call this.
    /// Any malformed or wrong commit is fatal for this one bootstrap.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn take_private_commit(
        &mut self,
        marker: &str,
        now: Instant,
        live_cookie: Option<([u8; 32], Instant)>,
    ) -> Option<BoundDashboard> {
        let pending = self.pending.take()?;
        if !self.lease.live()
            || !live_age(now, pending.opened, COMMIT_WINDOW)
            || !valid_ascii_code(marker, 32)
            || !bool::from(pending.marker_digest.ct_eq(&super::digest(marker)))
            || !check_session(now, live_cookie, &pending.session_digest)
        {
            return None;
        }
        Some(BoundDashboard {
            lease: self.lease.clone(),
            session_digest: pending.session_digest,
        })
    }
}

fn check_session(
    now: Instant,
    live_cookie: Option<([u8; 32], Instant)>,
    expected: &[u8; 32],
) -> bool {
    live_cookie.is_some_and(|(digest, last_used)| {
        live_age(now, last_used, super::SESSION_LIFETIME) && bool::from(digest.ct_eq(expected))
    })
}
fn live_age(now: Instant, then: Instant, deadline: Duration) -> bool {
    now.checked_duration_since(then)
        .is_some_and(|age| age < deadline)
}
fn valid_ascii_code(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}
fn exact_native_query(query: Option<&str>) -> bool {
    let Some((theme, token)) = query
        .and_then(|uri| uri.strip_prefix("surface=desktop&chrome=native&platform=linux&theme="))
        .and_then(|tail| tail.split_once("&bootstrap="))
    else {
        return false;
    };
    matches!(theme, "system" | "dark" | "light") && valid_ascii_code(token, 32)
}

#[cfg(test)]
mod tests {
    use super::*;
    const EXACT: &str = "surface=desktop&chrome=native&platform=linux&theme=system&bootstrap=0123456789abcdefghijklmnopqrstuv";
    const COOKIE: [u8; 32] = [7; 32];

    #[test]
    fn recognizes_only_the_three_compiled_launch_urls() {
        for theme in ["system", "light", "dark"] {
            assert!(exact_native_query(Some(&EXACT.replace("system", theme))));
        }
        for bad in [
            EXACT.replace("theme=system", "theme="),
            EXACT.replace("system", "auto"),
            EXACT.replace("system", "%73ystem"),
            EXACT.replace("surface=desktop", "surface=browser"),
            EXACT.replace("chrome=native", "chrome=browser"),
            EXACT.replace("platform=linux", "platform=mac"),
            EXACT.replace("theme=system", "theme=light&theme=system"),
            format!("{EXACT}&cookie=fake"),
            EXACT[16..].to_string(),
        ] {
            assert!(!exact_native_query(Some(&bad)));
        }
        assert!(!exact_native_query(None));
    }

    #[test]
    fn consumes_once_and_stays_bound_to_the_live_session_and_peer() {
        let lease = OwnedPeerLease::new();
        let mut anchor = BootstrapAnchor::new(lease.observer());
        let now = Instant::now();
        let marker = anchor.issue(Some(EXACT), now, COOKIE).unwrap();
        assert!(anchor.issue(Some(EXACT), now, COOKIE).is_none());
        let live = Some((COOKIE, now));
        let bound = anchor.take_private_commit(&marker, now, live).unwrap();
        assert!(anchor.take_private_commit(&marker, now, live).is_none());
        assert!(bound.current(now, live));
        assert!(!bound.current(now, Some(([8; 32], now))));
        assert!(!bound.current(now, None));
        assert!(!bound.current(now + super::super::SESSION_LIFETIME, live));
        drop(lease);
        assert!(!bound.current(now, live));
    }

    #[test]
    fn retires_on_wrong_marker_or_session_deadline_or_owner() {
        let now = Instant::now();
        for case in 0..5 {
            let mut lease = Some(OwnedPeerLease::new());
            let mut anchor = BootstrapAnchor::new(lease.as_ref().unwrap().observer());
            let marker = anchor.issue(Some(EXACT), now, COOKIE).unwrap();
            let (mark, time, cookie) = match case {
                0 => ("wrong", now, Some((COOKIE, now))),
                1 => (marker.as_str(), now, Some(([8; 32], now))),
                2 => (marker.as_str(), now + COMMIT_WINDOW, Some((COOKIE, now))),
                3 => (marker.as_str(), now, None),
                _ => {
                    drop(lease.take());
                    (marker.as_str(), now, Some((COOKIE, now)))
                }
            };
            assert!(anchor.take_private_commit(mark, time, cookie).is_none());
            assert!(
                anchor
                    .take_private_commit(&marker, now, Some((COOKIE, now)))
                    .is_none()
            );
        }
    }

    #[test]
    fn generic_dashboard_bootstrap_cannot_be_recast_as_native() {
        let lease = OwnedPeerLease::new();
        let mut anchor = BootstrapAnchor::new(lease.observer());
        assert!(
            anchor
                .issue(
                    Some("bootstrap=0123456789abcdefghijklmnopqrstuv"),
                    Instant::now(),
                    COOKIE
                )
                .is_none()
        );
        assert!(anchor.issue(Some(EXACT), Instant::now(), COOKIE).is_none());
    }

    #[test]
    fn no_issue_after_owner_loss() {
        let lease = OwnedPeerLease::new();
        let mut anchor = BootstrapAnchor::new(lease.observer());
        drop(lease);
        assert!(anchor.issue(Some(EXACT), Instant::now(), COOKIE).is_none());
    }
}

#[cfg(test)]
mod listener_boundary {
    use super::*;

    #[test]
    fn exact_pending_bootstrap_is_not_independent_listener_proof() {
        let owner=OwnedPeerLease::new();
        let mut anchor=BootstrapAnchor::new(owner.observer());
        let now=Instant::now();
        let active=Some(([7;32],now));
        assert_eq!(anchor.listener_evidence(now,active),ListenerEvidence::Absent);
        let route="surface=desktop&chrome=native&platform=linux&theme=dark&bootstrap=00000000000000000000000000000000";
        let marker=anchor.issue(Some(route),now,[7;32]).unwrap();
        assert_eq!(anchor.listener_evidence(now,active),ListenerEvidence::AwaitingCommit);
        assert_eq!(anchor.listener_evidence(now,Some(([8;32],now))),ListenerEvidence::Absent);
        let bound=anchor.take_private_commit(&marker,now,active).unwrap();
        assert_eq!(anchor.listener_evidence(now,active),ListenerEvidence::Absent);
        bound.publish_setup_binding();
        assert_eq!(anchor.listener_evidence(now,active),ListenerEvidence::Committed);
        assert_eq!(anchor.listener_evidence(now,Some(([8;32],now))),ListenerEvidence::Absent);
        drop(owner);
        assert_eq!(anchor.listener_evidence(now,active),ListenerEvidence::Absent);
    }
}
