//! Bounded first-occurrence selection of already admitted diagnostic display
//! rows. No process, path, workspace, OS command, or host callback enters here.
#![cfg(any(test, target_arch = "wasm32"))]

use relai_diagnostics_presentation::{Compare, Decision, KeyHint, Projection, Selector};

mod mutation_health;

const REFUSED: i32 = -1;
const SELECTED: i32 = 1;
const COMPARE: i32 = 2;
const DUPLICATE: i32 = 3;
const FULL: i32 = 4;

#[derive(Default)]
struct State {
    selector: Option<Selector>,
    pending: Option<(u32, Compare)>,
    truncated: Option<bool>,
    last_ticket: u32,
}

impl State {
    fn begin(&mut self, limit: u32) -> bool {
        if self.selector.is_some() {
            return false;
        }
        let Some(selector) = Selector::new(limit as usize) else {
            return false;
        };
        self.clear();
        self.selector = Some(selector);
        true
    }

    fn clear(&mut self) {
        self.selector = None;
        self.pending = None;
        self.truncated = None;
        // Never reuse a request ticket after Reset or Begin.
    }

    fn note(&mut self, decision: Decision) -> i32 {
        self.pending = None;
        match decision {
            Decision::Compare(request) => {
                let Some(ticket) = self.last_ticket.checked_add(1) else {
                    self.clear();
                    return REFUSED;
                };
                self.last_ticket = ticket;
                self.pending = Some((ticket, request));
                COMPARE
            }
            Decision::Selected(_) => SELECTED,
            Decision::Duplicate { .. } => DUPLICATE,
            Decision::Full => FULL,
        }
    }

    fn offer(&mut self, hint: KeyHint) -> i32 {
        match self.selector.as_mut().and_then(|s| s.offer(hint)) {
            Some(decision) => self.note(decision),
            None => REFUSED,
        }
    }

    fn compare(&mut self, ticket: u32, earlier: &[u16], incoming: &[u16]) -> i32 {
        let Some((current, request)) = self.pending else {
            return REFUSED;
        };
        if ticket != current {
            return REFUSED;
        }
        match self
            .selector
            .as_mut()
            .and_then(|s| s.compare(request, earlier, incoming))
        {
            Some(decision) => self.note(decision),
            None => REFUSED,
        }
    }

    fn finish(&mut self, raw_count: u32) -> Option<Projection> {
        if self.pending.is_some() {
            return None;
        }
        let projection = self.selector.take()?.finish(raw_count)?;
        self.truncated = Some(projection.truncated);
        Some(projection)
    }
}

#[cfg(all(
    target_arch = "wasm32",
    target_os = "unknown",
    not(target_feature = "atomics")
))]
mod wasm {
    use super::{KeyHint, REFUSED, State, mutation_health::Turn as HealthTurn};
    use core::{cell::RefCell, ptr, slice};
    use relai_diagnostics_presentation::{
        MAX_COMPARE_UNITS, MAX_RESULTS,
        validation::{OBSERVATION_WORDS, Observations},
    };

    static mut DIGEST: [u8; 32] = [0; 32];
    static mut EARLIER: [u16; MAX_COMPARE_UNITS] = [0; MAX_COMPARE_UNITS];
    static mut INCOMING: [u16; MAX_COMPARE_UNITS] = [0; MAX_COMPARE_UNITS];
    static mut REQUEST: [u32; 6] = [0; 6];
    static mut POSITIONS: [u32; MAX_RESULTS] = [0; MAX_RESULTS];

    // Validation uses separate scratch. It cannot overwrite an in-flight
    // diagnostic comparison or retain host data besides scalar observations.
    static mut VALIDATION_ROWS: [u16; MAX_COMPARE_UNITS] = [0; MAX_COMPARE_UNITS];
    static mut VALIDATION_FACTS: [u32; OBSERVATION_WORDS] = [0; OBSERVATION_WORDS];

    thread_local! {
        static STATE: RefCell<State> = RefCell::new(State::default());
        static HEALTH: RefCell<HealthTurn> = RefCell::new(HealthTurn::default());
    }

    fn clear_windows() {
        // SAFETY: these separate aligned fixed arrays cannot be shared or
        // accessed by the host while an import-free synchronous call runs.
        unsafe {
            ptr::write_bytes((&raw mut EARLIER).cast::<u16>(), 0, MAX_COMPARE_UNITS);
            ptr::write_bytes((&raw mut INCOMING).cast::<u16>(), 0, MAX_COMPARE_UNITS);
        }
    }

    fn clear_scratch() {
        clear_windows();
        // SAFETY: same fixed-buffer guarantees as clear_windows.
        unsafe {
            (&raw mut DIGEST).write([0; 32]);
            (&raw mut REQUEST).write([0; 6]);
            (&raw mut POSITIONS).write([0; MAX_RESULTS]);
        }
    }

    fn publish_request(state: &State) {
        let mut words = [0; 6];
        if let Some((ticket, request)) = state.pending {
            words = [
                ticket,
                request.earlier,
                request.incoming,
                request.offset as u32,
                (request.offset >> 32) as u32,
                request.units,
            ];
        }
        // SAFETY: plain write of the single entire non-shared buffer.
        unsafe {
            (&raw mut REQUEST).write(words);
        }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn abi_version() -> u32 {
        2
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn health_begin(scope: u32) -> i32 {
        HEALTH.with_borrow_mut(|turn| turn.begin(scope))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn health_receive(
        ticket: i32,
        kind: u32,
        count: u32,
        flags: u32,
        has_time: u32,
        epoch_ms: f64,
    ) -> i32 {
        HEALTH.with_borrow_mut(|turn| turn.receive(ticket, kind, count, flags, has_time, epoch_ms))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn health_reset() -> i32 {
        HEALTH.with_borrow_mut(HealthTurn::reset);
        0
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn digest_ptr() -> u32 {
        (&raw mut DIGEST).cast::<u8>() as u32
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn earlier_ptr() -> u32 {
        (&raw mut EARLIER).cast::<u16>() as u32
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn incoming_ptr() -> u32 {
        (&raw mut INCOMING).cast::<u16>() as u32
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn request_ptr() -> u32 {
        (&raw mut REQUEST).cast::<u32>() as u32
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn positions_ptr() -> u32 {
        (&raw mut POSITIONS).cast::<u32>() as u32
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn validation_rows_ptr() -> u32 {
        (&raw mut VALIDATION_ROWS).cast::<u16>() as u32
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn validation_facts_ptr() -> u32 {
        (&raw mut VALIDATION_FACTS).cast::<u32>() as u32
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn validation_fold(size: u32) -> i32 {
        let len = size as usize;
        if !(1..=MAX_COMPARE_UNITS).contains(&len) {
            return REFUSED;
        }
        let row = (&raw mut VALIDATION_ROWS).cast::<u16>();
        // SAFETY: the fixed distinct buffers cannot move, and the host
        // cannot access them concurrently. No borrow survives this call.
        let facts = unsafe {
            let previous = Observations::from_words((&raw const VALIDATION_FACTS).read());
            let merged =
                previous.and_then(|previous| previous.fold(slice::from_raw_parts(row, len)));
            ptr::write_bytes(row, 0, len);
            merged
        };
        let Some(facts) = facts else {
            return REFUSED;
        };
        unsafe {
            (&raw mut VALIDATION_FACTS).write(facts.words());
        }
        0
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn validation_outcome(
        total: u32,
        context: u32,
        executed: u32,
        reused: u32,
    ) -> i32 {
        let input = unsafe { (&raw const VALIDATION_FACTS).read() };
        Observations::from_words(input)
            .and_then(|facts| facts.outcome(total, context, executed, reused))
            .map_or(REFUSED, |outcome| outcome.encode() as i32)
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn begin(limit: u32) -> i32 {
        STATE.with_borrow_mut(|state| {
            if state.begin(limit) {
                clear_scratch();
                0
            } else {
                REFUSED
            }
        })
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn reset() -> i32 {
        STATE.with_borrow_mut(State::clear);
        clear_scratch();
        0
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn offer(units_lo: u32, units_hi: u32) -> i32 {
        // SAFETY: the 32-byte input cannot be written by the host until the
        // call returns. No borrowed data or annotation survives a call.
        let fingerprint = unsafe {
            let digest = (&raw const DIGEST).read();
            (&raw mut DIGEST).write([0; 32]);
            digest
        };
        STATE.with_borrow_mut(|state| {
            let status = state.offer(KeyHint {
                fingerprint,
                units: u64::from(units_lo) | (u64::from(units_hi) << 32),
            });
            publish_request(state);
            status
        })
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn compare(ticket: u32) -> i32 {
        STATE.with_borrow_mut(|state| {
            let Some((active, request)) = state.pending else {
                clear_windows();
                return REFUSED;
            };
            let len = request.units as usize;
            if ticket != active || !(1..=MAX_COMPARE_UNITS).contains(&len) {
                clear_windows();
                return REFUSED;
            }
            let a = (&raw mut EARLIER).cast::<u16>();
            let b = (&raw mut INCOMING).cast::<u16>();
            // SAFETY: both pointers name separate aligned fixed arrays.
            // len is checked, there is no aliasing or concurrent host
            // access, and slices do not live past the synchronous call.
            let status = unsafe {
                let result = state.compare(
                    ticket,
                    slice::from_raw_parts(a, len),
                    slice::from_raw_parts(b, len),
                );
                ptr::write_bytes(a, 0, len);
                ptr::write_bytes(b, 0, len);
                result
            };
            publish_request(state);
            status
        })
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn finish(raw_count: u32) -> i32 {
        STATE.with_borrow_mut(|state| {
            let Some(receipt) = state.finish(raw_count) else {
                return REFUSED;
            };
            let count = receipt.positions.len();
            if count > MAX_RESULTS {
                state.clear();
                return REFUSED;
            }
            // SAFETY: checked length; the output is distinct from the Vec.
            unsafe {
                ptr::copy_nonoverlapping(
                    receipt.positions.as_ptr(),
                    (&raw mut POSITIONS).cast::<u32>(),
                    count,
                );
            }
            count as i32
        })
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn truncated() -> i32 {
        STATE.with_borrow(|state| state.truncated.map_or(REFUSED, i32::from))
    }
}

#[cfg(all(
    target_arch = "wasm32",
    any(not(target_os = "unknown"), target_feature = "atomics")
))]
compile_error!("diagnostic presentation requires unshared wasm32-unknown-unknown memory");

#[cfg(test)]
mod tests;
