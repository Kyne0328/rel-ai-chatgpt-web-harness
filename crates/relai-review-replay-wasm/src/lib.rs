//! No paths, workspace identity, checkpoint record, or access ticket crosses
//! this ABI. The admitted caller supplies exact UTF-8 payload chunks and hex.
#![cfg(all(
    target_arch = "wasm32",
    target_os = "unknown",
    not(target_feature = "atomics")
))]

use relai_review_replay::ReplayChecksum;
use std::cell::RefCell;

const INPUT_BYTES: usize = 16 * 1024;
const SHA256_HEX_BYTES: usize = 64;
static mut INPUT: [u8; INPUT_BYTES] = [0; INPUT_BYTES];
thread_local! {
    static HASH: RefCell<Option<ReplayChecksum>> = const { RefCell::new(None) };
}

#[unsafe(no_mangle)]
pub extern "C" fn abi_version() -> u32 {
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn input_ptr() -> u32 {
    (&raw mut INPUT).cast::<u8>() as u32
}

#[unsafe(no_mangle)]
pub extern "C" fn begin() {
    reset();
    HASH.with_borrow_mut(|state| *state = Some(ReplayChecksum::default()));
}

#[unsafe(no_mangle)]
pub extern "C" fn feed(size: u32) -> i32 {
    let size = size as usize;
    if size == 0 || size > INPUT_BYTES {
        reset();
        return -1;
    }
    let result = HASH.with_borrow_mut(|state| {
        let Some(hash) = state else { return -1 };
        // No host callbacks or threads can alias the input during this call.
        let bytes = unsafe { core::slice::from_raw_parts((&raw const INPUT).cast::<u8>(), size) };
        hash.update(bytes);
        0
    });
    unsafe { core::ptr::write_bytes((&raw mut INPUT).cast::<u8>(), 0, size) };
    result
}

#[unsafe(no_mangle)]
pub extern "C" fn finish() -> i32 {
    let result = HASH.with_borrow_mut(|state| {
        let Some(hash) = state.take() else { return -1 };
        let hex = unsafe {
            core::slice::from_raw_parts((&raw const INPUT).cast::<u8>(), SHA256_HEX_BYTES)
        };
        i32::from(hash.matches(hex))
    });
    unsafe { core::ptr::write_bytes((&raw mut INPUT).cast::<u8>(), 0, SHA256_HEX_BYTES) };
    result
}

#[unsafe(no_mangle)]
pub extern "C" fn reset() {
    HASH.with_borrow_mut(|state| *state = None);
    unsafe { core::ptr::write_bytes((&raw mut INPUT).cast::<u8>(), 0, INPUT_BYTES) };
}
