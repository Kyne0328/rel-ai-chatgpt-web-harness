//! Stateless ABI. No file, path, host import, allocator or persistent session.
//! Each synchronous call consumes one fixed buffer; JS keeps independent
//! cursors alongside in-flight asynchronous host-owned reads.
#![cfg(all(
    target_arch = "wasm32",
    target_os = "unknown",
    not(target_feature = "atomics")
))]
use relai_ordinary_read::selection;
const UNITS: usize = 32768;
const MAX_SAFE: f64 = 9_007_199_254_740_991.0;
static mut BUFFER: [u16; UNITS] = [0; UNITS];
static mut RECEIPT: [u32; 3] = [0; 3];

#[unsafe(no_mangle)]
pub extern "C" fn abi_version() -> u32 {
    1
}
#[unsafe(no_mangle)]
pub extern "C" fn input_ptr() -> u32 {
    (&raw mut BUFFER).cast::<u16>() as u32
}
#[unsafe(no_mangle)]
pub extern "C" fn receipt_ptr() -> u32 {
    (&raw mut RECEIPT).cast::<u32>() as u32
}
#[unsafe(no_mangle)]
pub extern "C" fn scan(size: u32, lines: f64, first: u32, end: u32, remaining: u32) -> f64 {
    if size as usize > UNITS * 2
        || !lines.is_finite()
        || lines.fract() != 0.0
        || !(0.0..=MAX_SAFE - size as f64 - 1.0).contains(&lines)
        || !(1..=10_000_000).contains(&first)
        || end > 10_000_000
        || (end != 0 && end < first)
    {
        return -1.0;
    }
    // SAFETY: import-free, non-shared wasm; the fixed, aligned buffers cannot
    // move. Lengths checked above, no reference survives an exported call.
    let data =
        unsafe { core::slice::from_raw_parts((&raw const BUFFER).cast::<u8>(), size as usize) };
    let row = selection::scan(
        data,
        lines as u64,
        first.into(),
        (end != 0).then_some(end.into()),
        remaining as usize,
    );
    unsafe {
        (&raw mut RECEIPT).write([row.from as u32, row.len as u32, row.truncated as u32]);
    }
    row.lines as f64
}
#[unsafe(no_mangle)]
pub extern "C" fn displayed_end(first: u32, end: u32, lines: f64) -> f64 {
    if first == 0
        || !lines.is_finite()
        || !(0.0..=MAX_SAFE).contains(&lines)
        || lines.fract() != 0.0
    {
        return -1.0;
    }
    selection::displayed_end(first.into(), (end != 0).then_some(end.into()), lines as u64) as f64
}
#[unsafe(no_mangle)]
pub extern "C" fn trim_tail(size: u32) -> i32 {
    if size as usize > UNITS {
        return -1;
    }
    // SAFETY: fixed and aligned UTF-16 buffer; bounded and non-shared as above.
    let data =
        unsafe { core::slice::from_raw_parts((&raw const BUFFER).cast::<u16>(), size as usize) };
    selection::trim_tail(data, 0xfffd) as i32
}
