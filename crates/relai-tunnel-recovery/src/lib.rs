//! One owner per configured tunnel. The host supplies observed states, timers,
//! and the actual restart primitive. This owner alone decides when to invoke it.
//! No filesystem, network, subprocess, environment, or credential access.
#[derive(Default)]
pub struct Recovery {
    serial: u64,
    active: u64,
    queued: u64,
    attempt: u32,
    obsolete: bool,
    deferred: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum Action {
    None,
    Schedule,
    Start,
    Join,
    RememberOutage,
    ScheduleRemembered,
}

#[derive(Default)]
pub struct Status<'a> {
    pub state: &'a str,
    pub mode: &'a str,
    pub code: &'a str,
    pub server_stopped: bool,
}

impl Status<'_> {
    fn terminal(&self) -> bool {
        matches!(
            self.code,
            "tunnel_authentication_failed"
                | "tunnel_access_denied"
                | "tunnel_not_found"
                | "tunnel_runtime_unavailable"
                | "tunnel_credentials_unavailable"
                | "secure_tunnel_stop_failed"
        )
    }
    fn independent(&self) -> bool {
        matches!(self.state, "running" | "disabled")
            || (self.state == "degraded" && self.mode == "in_place")
    }
}

pub fn default_delay_ms(attempt: u32) -> u32 {
    [1000, 2000, 5000, 10000, 30000][attempt.saturating_sub(1).min(4) as usize]
}

impl Recovery {
    pub fn queued(&self) -> u64 {
        self.queued
    }
    pub fn active(&self) -> u64 {
        self.active
    }
    pub fn attempt(&self) -> u32 {
        self.attempt
    }
    fn ticket(&mut self) -> u64 {
        // Never recycle identity from an old timer or restart.
        self.serial = self
            .serial
            .checked_add(1)
            .expect("tunnel recovery ticket exhausted");
        self.serial
    }
    pub fn cancel(&mut self) {
        self.queued = 0;
        self.attempt = 0;
        self.deferred = false;
        self.obsolete = self.active != 0;
    }
    fn schedule(&mut self) -> Action {
        self.queued = self.ticket();
        self.attempt = self.attempt.saturating_add(1);
        Action::Schedule
    }
    pub fn observe(&mut self, s: Status<'_>) -> Action {
        if s.independent()
            || (s.state == "failed" && s.terminal())
            || (s.state == "stopped" && (self.active == 0 || self.obsolete))
        {
            self.cancel();
            return Action::None;
        }
        if !matches!(s.state, "degraded" | "failed") || self.queued != 0 {
            return Action::None;
        }
        if self.active == 0 {
            return self.schedule();
        }
        if self.obsolete {
            self.deferred = true;
            return Action::RememberOutage;
        }
        Action::None
    }
    fn start(&mut self) -> Action {
        self.active = self.ticket();
        self.obsolete = false;
        self.queued = 0;
        Action::Start
    }
    pub fn manual(&mut self) -> Action {
        if self.active != 0 && !self.obsolete {
            return Action::Join;
        }
        self.cancel();
        self.start()
    }
    pub fn fire(&mut self, ticket: u64) -> Action {
        if ticket == 0 || self.queued != ticket {
            return Action::None;
        }
        self.start()
    }
    pub fn finish(&mut self, ticket: u64, s: Status<'_>) -> Action {
        if ticket == 0 || self.active != ticket {
            return Action::None;
        }
        self.active = 0;
        if self.obsolete {
            self.obsolete = false;
            if self.deferred {
                self.deferred = false;
                self.schedule();
                return Action::ScheduleRemembered;
            }
            return Action::None;
        }
        if s.independent() || s.terminal() || s.server_stopped {
            self.cancel();
            return Action::None;
        }
        self.schedule()
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm {
    use super::*;
    use std::sync::Mutex;

    // Each supervisor instantiates a separate module. No registration, shared
    // linear memory, or per-connection pool that can leak across accounts.
    static OWNER: Mutex<Recovery> = Mutex::new(Recovery {
        serial: 0,
        active: 0,
        queued: 0,
        attempt: 0,
        obsolete: false,
        deferred: false,
    });
    static mut INPUT: [u8; 384] = [0; 384];
    #[unsafe(no_mangle)]
    pub extern "C" fn abi_version() -> u32 {
        1
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn input_ptr() -> *mut u8 {
        (&raw mut INPUT).cast()
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn queued() -> u64 {
        OWNER.lock().unwrap().queued()
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn active() -> u64 {
        OWNER.lock().unwrap().active()
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn attempt() -> u32 {
        OWNER.lock().unwrap().attempt()
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn default_delay(attempt: u32) -> u32 {
        default_delay_ms(attempt)
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn event(kind: u32, ticket: u64, ns: u32, nm: u32, nc: u32, server: u32) -> u32 {
        // No threads or imports can mutate this fixed input during the call.
        let buf = unsafe { (&raw const INPUT).read() };
        fn field(input: &[u8], n: u32) -> &str {
            input
                .get(..n as usize)
                .and_then(|s| std::str::from_utf8(s).ok())
                .unwrap_or("")
        }
        let status = Status {
            state: field(&buf[..128], ns),
            mode: field(&buf[128..256], nm),
            code: field(&buf[256..], nc),
            server_stopped: server == 0,
        };
        let mut r = OWNER.lock().unwrap();
        (match kind {
            1 => r.observe(status),
            2 => r.manual(),
            3 => r.fire(ticket),
            4 => r.finish(ticket, status),
            5 => {
                r.cancel();
                Action::None
            }
            _ => Action::None,
        }) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn s(state: &str) -> Status<'_> {
        Status {
            state,
            ..Default::default()
        }
    }
    #[test]
    fn stale_timer_and_completion_never_restart_a_replacement() {
        let mut r = Recovery::default();
        assert_eq!(r.observe(s("failed")), Action::Schedule);
        let timer = r.queued();
        r.cancel();
        assert_eq!(r.fire(timer), Action::None);
        assert_eq!(r.manual(), Action::Start);
        let old = r.active();
        r.cancel();
        r.manual();
        let current = r.active();
        assert_eq!(r.finish(old, s("failed")), Action::None);
        assert_eq!(r.active(), current);
        assert_eq!(r.manual(), Action::Join);
        assert_eq!(r.finish(current, s("running")), Action::None);
        assert_eq!((r.active(), r.queued(), r.attempt()), (0, 0, 0));
    }
    #[test]
    fn defer_exactly_one_new_outage_until_obsolete_child_finishes() {
        let mut r = Recovery::default();
        r.manual();
        let old = r.active();
        r.observe(s("running"));
        for _ in 0..3 {
            assert_eq!(r.observe(s("failed")), Action::RememberOutage);
        }
        assert_eq!(r.queued(), 0);
        assert_eq!(r.finish(old, s("running")), Action::ScheduleRemembered);
        let timer = r.queued();
        assert_eq!(r.fire(timer), Action::Start);
        assert_eq!(r.fire(timer), Action::None);
    }
    #[test]
    fn failed_stop_and_in_place_never_restart_and_backoff_is_bounded() {
        let mut r = Recovery::default();
        assert_eq!(
            r.observe(Status {
                state: "failed",
                code: "secure_tunnel_stop_failed",
                ..Default::default()
            }),
            Action::None
        );
        assert_eq!(
            r.observe(Status {
                state: "degraded",
                mode: "in_place",
                ..Default::default()
            }),
            Action::None
        );
        assert_eq!(default_delay_ms(1), 1000);
        assert_eq!(default_delay_ms(u32::MAX), 30000);
    }
}
