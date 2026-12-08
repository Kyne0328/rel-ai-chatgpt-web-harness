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

const OUT_BYTES: usize = 512 * 1024;
static mut OUT: [u8; OUT_BYTES] = [0; OUT_BYTES];
#[unsafe(no_mangle)]
pub extern "C" fn output_ptr() -> u32 {
    (&raw mut OUT).cast::<u8>() as u32
}
fn plan_for(bytes: f64, at: f64, budget: u32) -> Option<relai_read_action::retained_cursor::Plan> {
    if ![bytes, at]
        .iter()
        .all(|n| n.is_finite() && n.fract() == 0.0 && (0.0..=MAX_SAFE).contains(n))
    {
        return None;
    }
    relai_read_action::retained_cursor::Plan::new(bytes as u64, at as u64, budget as usize)
}
#[unsafe(no_mangle)]
pub extern "C" fn cursor_plan(bytes: f64, at: f64, budget: u32) -> f64 {
    let Some(plan) = plan_for(bytes, at, budget) else {
        return -1.0;
    };
    unsafe {
        (&raw mut RECEIPT).write([plan.length() as u32, 0, 0]);
    }
    plan.offset() as f64
}
#[unsafe(no_mangle)]
pub extern "C" fn cursor_finish(bytes: f64, at: f64, budget: u32, actual: u32) -> i32 {
    let Some(plan) = plan_for(bytes, at, budget) else {
        return -1;
    };
    if actual as usize > UNITS * 2 {
        return -1;
    }
    // Each call is synchronous and import-free. No global or hidden I/O;
    // the caller only supplies the bytes its own read produced.
    let data =
        unsafe { core::slice::from_raw_parts((&raw const BUFFER).cast::<u8>(), actual as usize) };
    let Ok(result) = plan.finish(data, None, None) else {
        return -2;
    };
    let out = unsafe { core::slice::from_raw_parts_mut((&raw mut OUT).cast::<u8>(), OUT_BYTES) };
    let mut writer = std::io::Cursor::new(out);
    if serde_json::to_writer(&mut writer, &result).is_err() {
        return -1;
    }
    writer.position() as i32
}
