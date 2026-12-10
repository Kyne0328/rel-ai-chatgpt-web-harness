//! Synchronous import-free bridge. It receives only phase, Date.parse numbers,
//! and roster length, and returns positions in that same owner's observation.
#![cfg(all(
    target_arch = "wasm32",
    target_os = "unknown",
    not(target_feature = "atomics")
))]

use relai_process_records::{MAX_LIST_LIMIT, Phase, StockList, StockOrder, StockSelection};
use std::cell::RefCell;

const PHASES: [Phase; 7] = [
    Phase::Starting,
    Phase::Running,
    Phase::Stopping,
    Phase::Orphaned,
    Phase::Stopped,
    Phase::Exited,
    Phase::Failed,
];
struct Scan {
    selection: StockSelection,
    rows: Option<StockList>,
    expected: u32,
    consumed: u32,
}
thread_local! {
    static SCAN: RefCell<Option<Scan>> = const { RefCell::new(None) };
}
static mut OUTPUT: [u32; MAX_LIST_LIMIT] = [0; MAX_LIST_LIMIT];

#[unsafe(no_mangle)]
pub extern "C" fn abi_version() -> u32 {
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn output_ptr() -> u32 {
    (&raw mut OUTPUT).cast::<u32>() as u32
}

#[unsafe(no_mangle)]
pub extern "C" fn begin(phase: i32, flags: u32, limit: f64, expected: u32) -> i32 {
    reset();
    let (wanted, impossible) = match phase {
        -1 => (None, false),
        -2 => (None, true),
        x if x >= 0 && (x as usize) < PHASES.len() => (Some(PHASES[x as usize]), false),
        _ => return -1,
    };
    if flags & !3 != 0 {
        return -1;
    }
    let selection = StockSelection::new(wanted, impossible, flags & 1 != 0, flags & 2 != 0, limit);
    SCAN.with_borrow_mut(|slot| {
        *slot = Some(Scan {
            selection,
            rows: Some(StockList::new(selection)),
            expected,
            consumed: 0,
        });
    });
    selection.page_limit() as i32
}

#[unsafe(no_mangle)]
pub extern "C" fn observe(phase: u32, started: f64, ended: f64, has_end: u32) -> i32 {
    let Some(phase) = PHASES.get(phase as usize).copied() else {
        return -1;
    };
    if has_end > 1 {
        return -1;
    }
    SCAN.with_borrow_mut(|slot| {
        let Some(scan) = slot else { return -1 };
        let Some(rows) = &mut scan.rows else {
            return -1;
        };
        if scan.consumed >= scan.expected {
            return -1;
        }
        rows.observe(
            scan.consumed,
            phase,
            started,
            (has_end == 1).then_some(ended),
        );
        scan.consumed += 1;
        0
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn finish() -> i32 {
    SCAN.with_borrow_mut(|slot| {
        let Some(scan) = slot else { return -1 };
        if scan.consumed != scan.expected {
            return -1;
        }
        let Some(rows) = scan.rows.take() else {
            return -1;
        };
        match rows.finish() {
            StockOrder::HostCompatibility => -2,
            StockOrder::Ranked(positions) => {
                let n = positions.len();
                // Fixed disjoint output, sole synchronous owner.
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        positions.as_ptr(),
                        (&raw mut OUTPUT).cast::<u32>(),
                        n,
                    )
                };
                n as i32
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn matches(phase: u32) -> i32 {
    let Some(phase) = PHASES.get(phase as usize).copied() else {
        return -1;
    };
    SCAN.with_borrow(|slot| match slot {
        Some(scan) if scan.rows.is_none() => i32::from(scan.selection.admits(phase)),
        _ => -1,
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn reset() {
    SCAN.with_borrow_mut(|slot| *slot = None);
}
