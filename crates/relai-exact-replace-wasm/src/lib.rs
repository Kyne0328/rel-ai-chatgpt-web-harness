//! Streaming UTF-16 spans for a single already admitted exact edit.
//! Also supplies read-only structured batch budgeting from numeric custody
//! observations. This module cannot authorize, read, replace, or write any file.
#![cfg(any(test, target_arch = "wasm32"))]

use relai_exact_replace::{MAX_FIRST_MATCHES, Observation, Span, Utf16Matcher};

const NEEDLE_UNITS: usize = 50_000;
const CHUNK_UNITS: usize = 4_096;
const SAFE_INDEX: u64 = (1u64 << 53) - 1;
const RECEIPT_WORDS: usize = 8 + 4 * MAX_FIRST_MATCHES;
const DENIED: i32 = -1;

struct Active {
    token: i32,
    matcher: Utf16Matcher,
}

#[derive(Default)]
struct State {
    last_token: i32,
    active: Option<Active>,
}

fn admissible_chunk(processed: u64, size: usize) -> bool {
    size <= CHUNK_UNITS
        && processed
            .checked_add(size as u64)
            .is_some_and(|end| end <= SAFE_INDEX)
}

impl State {
    fn begin(&mut self, needle: &[u16], occurrence: u64) -> i32 {
        if self.active.is_some()
            || needle.is_empty()
            || needle.len() > NEEDLE_UNITS
            || !(1..=SAFE_INDEX).contains(&occurrence)
        {
            return DENIED;
        }
        let Some(token) = self.last_token.checked_add(1) else {
            return DENIED;
        };
        let Ok(matcher) = Utf16Matcher::new(needle, occurrence) else {
            return DENIED;
        };
        self.active = Some(Active { token, matcher });
        self.last_token = token;
        token
    }

    fn feed(&mut self, token: i32, subject: &[u16]) -> i32 {
        let Some(active) = &mut self.active else {
            return DENIED;
        };
        if active.token != token
            || !admissible_chunk(active.matcher.units_processed(), subject.len())
        {
            return DENIED;
        }
        if active.matcher.feed(subject).is_ok() {
            0
        } else {
            DENIED
        }
    }

    fn finish(&mut self, token: i32) -> Option<[u32; RECEIPT_WORDS]> {
        if self.active.as_ref()?.token != token {
            return None;
        }
        let result = self.active.take()?.matcher.finish();
        Some(receipt(&result))
    }

    fn reset(&mut self) {
        // A stale caller's handle cannot control the next matcher.
        self.active = None;
    }
}

fn words(n: u64) -> [u32; 2] {
    [n as u32, (n >> 32) as u32]
}

fn put(span: Span, dst: &mut [u32]) {
    dst[..2].copy_from_slice(&words(span.start));
    dst[2..].copy_from_slice(&words(span.end));
}

fn receipt(result: &Observation) -> [u32; RECEIPT_WORDS] {
    let mut out = [0; RECEIPT_WORDS];
    out[..2].copy_from_slice(&words(result.count));
    if let Some(span) = result.selected {
        out[2] = 1;
        put(span, &mut out[3..7]);
    }
    out[7] = result.first_matches().len() as u32;
    for (&span, dst) in result
        .first_matches()
        .iter()
        .zip(out[8..].chunks_exact_mut(4))
    {
        put(span, dst);
    }
    out
}

#[cfg(all(
    target_arch = "wasm32",
    target_os = "unknown",
    not(target_feature = "atomics")
))]
mod wasm {
    use super::{CHUNK_UNITS, DENIED, NEEDLE_UNITS, RECEIPT_WORDS, State};
    use core::{cell::RefCell, ptr, slice};
    use relai_exact_replace::batch_preflight::{self, Budget};

    static mut NEEDLE: [u16; NEEDLE_UNITS] = [0; NEEDLE_UNITS];
    static mut CHUNK: [u16; CHUNK_UNITS] = [0; CHUNK_UNITS];
    static mut RECEIPT: [u32; RECEIPT_WORDS] = [0; RECEIPT_WORDS];

    thread_local! { static STATE: RefCell<State> = RefCell::new(State::default()); }

    #[unsafe(no_mangle)]
    pub extern "C" fn abi_version() -> u32 {
        1
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn needle_ptr() -> u32 {
        (&raw mut NEEDLE).cast::<u16>() as u32
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn chunk_ptr() -> u32 {
        (&raw mut CHUNK).cast::<u16>() as u32
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn receipt_ptr() -> u32 {
        (&raw mut RECEIPT).cast::<u32>() as u32
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn batch_shape(rows: u32, maximum: u32, compact_after: u32) -> i32 {
        batch_preflight::shape(rows, maximum, compact_after) as i32
    }

    /// The sign encodes the decision without another scratch buffer. NaN
    /// means an invalid observation; an excess is strictly negative because
    /// the supplied maximum must be nonnegative.
    #[unsafe(no_mangle)]
    pub extern "C" fn batch_budget(used: f64, observed: f64, maximum: f64) -> f64 {
        match batch_preflight::extend(used, observed, maximum) {
            Some(Budget::Available(total)) => total,
            Some(Budget::Exceeded(total)) => -total,
            None => f64::NAN,
        }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn begin(size: u32, occurrence_lo: u32, occurrence_hi: u32) -> i32 {
        let needle = (&raw mut NEEDLE).cast::<u16>();
        let size = size as usize;
        // SAFETY: the wasm buffer is fixed, aligned, and non-shared. The
        // function is synchronous and the import-free module can't reenter
        // host code. No borrowing or pointer survives this invocation.
        unsafe {
            (&raw mut RECEIPT).write([0; RECEIPT_WORDS]);
            if size > NEEDLE_UNITS {
                ptr::write_bytes(needle, 0, NEEDLE_UNITS);
                return DENIED;
            }
            let occurrence = u64::from(occurrence_lo) | (u64::from(occurrence_hi) << 32);
            let token = STATE.with_borrow_mut(|state| {
                state.begin(slice::from_raw_parts(needle, size), occurrence)
            });
            ptr::write_bytes(needle, 0, size);
            token
        }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn feed(token: i32, size: u32) -> i32 {
        let chunk = (&raw mut CHUNK).cast::<u16>();
        let size = size as usize;
        // SAFETY: as in begin, the slice is bounded and not retained. The
        // matcher sees only this fragment of the admitted subject.
        unsafe {
            if size > CHUNK_UNITS {
                ptr::write_bytes(chunk, 0, CHUNK_UNITS);
                return DENIED;
            }
            let status = STATE
                .with_borrow_mut(|state| state.feed(token, slice::from_raw_parts(chunk, size)));
            ptr::write_bytes(chunk, 0, size);
            status
        }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn finish(token: i32) -> i32 {
        let outcome = STATE.with_borrow_mut(|state| state.finish(token));
        // SAFETY: a fixed whole-array write, with numeric spans only.
        unsafe {
            (&raw mut RECEIPT).write(outcome.unwrap_or([0; RECEIPT_WORDS]));
        }
        if outcome.is_some() { 0 } else { DENIED }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn reset() -> i32 {
        STATE.with_borrow_mut(State::reset);
        // SAFETY: each buffer is a distinct fixed non-shared array. This
        // also clears any input prepared but not yet admitted by the host.
        unsafe {
            (&raw mut NEEDLE).write([0; NEEDLE_UNITS]);
            (&raw mut CHUNK).write([0; CHUNK_UNITS]);
            (&raw mut RECEIPT).write([0; RECEIPT_WORDS]);
        }
        0
    }
}

#[cfg(all(
    target_arch = "wasm32",
    any(not(target_os = "unknown"), target_feature = "atomics")
))]
compile_error!("exact replace requires unshared wasm32-unknown-unknown memory");

#[cfg(test)]
mod tests;
