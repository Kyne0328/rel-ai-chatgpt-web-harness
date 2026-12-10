//! Stateless ABI. No file, path, host import, allocator or persistent session.
//! Each synchronous call consumes one fixed buffer; JS keeps independent
//! cursors alongside in-flight asynchronous host-owned reads.
#![cfg(all(
    target_arch = "wasm32",
    target_os = "unknown",
    not(target_feature = "atomics")
))]
use relai_ordinary_read::{LineRange, selection};
use relai_read_action::{
    ReadHint,
    file_projection::{self, FileShape, Guidance},
};
use serde_json::Value;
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

/// Observe one independently transported decoded UTF-8 chunk. The pending
/// character and totals belong to this request, not to the WASM instance.
#[unsafe(no_mangle)]
pub extern "C" fn file_shape_chunk(size: u32, pending: u32) -> i32 {
    if size as usize > UNITS * 2 || !matches!(pending, 0 | 36 | 123) {
        return -1;
    }
    let data =
        unsafe { core::slice::from_raw_parts((&raw const BUFFER).cast::<u8>(), size as usize) };
    let (newlines, markers, next) = file_projection::measure_chunk(data, pending as u8);
    unsafe {
        (&raw mut RECEIPT).write([newlines as u32, markers as u32, next as u32]);
    }
    0
}

fn file_item(input: Value) -> Option<Value> {
    let bounded = |value: &Value| value.as_u64().filter(|&n| n <= MAX_SAFE as u64);
    let bytes = bounded(&input["bytes"])?;
    let returned = bounded(&input["returnedBytes"])?;
    let lines = bounded(&input["totalLines"])?;
    let truncated = input["truncated"].as_bool()?;
    let secondary = input["secondary"].as_bool()?;
    let mode = match input["mode"].as_str()? {
        "none" => Guidance::None,
        "compact" => Guidance::Compact,
        "full" => Guidance::Full,
        _ => return None,
    };
    let range = match &input["lineRange"] {
        Value::Null => None,
        row => {
            let first = bounded(&row["startLine"])?;
            let last = bounded(&row["endLine"])?;
            if bounded(&row["totalLines"])? != lines
                || !(1..=10_000_000).contains(&first)
                || last < first - 1
                || last > lines.max(first - 1)
            {
                return None;
            }
            Some(LineRange {
                start_line: first,
                end_line: last,
                total_lines: lines,
            })
        }
    };
    let mut item = file_projection::metadata(
        bytes,
        returned,
        lines,
        truncated,
        range.as_ref(),
        ReadHint::Public,
    );
    let shape = if secondary || matches!(mode, Guidance::None) {
        None
    } else {
        let row = &input["shape"];
        let bytes = bounded(&row["bytes"])?;
        let newlines = bounded(&row["newlines"])?;
        let markers = bounded(&row["markers"])?;
        if newlines > bytes || markers > bytes / 2 {
            return None;
        }
        Some(FileShape {
            bytes,
            lines: newlines + u64::from(bytes != 0),
            markers,
        })
    };
    file_projection::add_guidance(
        &mut item,
        input["extension"].as_str()?,
        shape,
        mode,
        secondary,
    );
    if let Some(hit) = input["cacheHit"].as_bool() {
        item["cacheHit"] = Value::Bool(hit);
    }
    Some(item)
}

/// Render the public metadata/advisory. No path, digest or selected content
/// is present in the control packet or the WASM JSON output.
#[unsafe(no_mangle)]
pub extern "C" fn file_metadata(size: u32) -> i32 {
    if !(1..=8192).contains(&size) {
        return -1;
    }
    let data =
        unsafe { core::slice::from_raw_parts((&raw const BUFFER).cast::<u8>(), size as usize) };
    let Some(item) = serde_json::from_slice(data).ok().and_then(file_item) else {
        return -1;
    };
    let out = unsafe { core::slice::from_raw_parts_mut((&raw mut OUT).cast::<u8>(), OUT_BYTES) };
    let mut writer = std::io::Cursor::new(out);
    if serde_json::to_writer(&mut writer, &item).is_err() {
        return -1;
    }
    writer.position() as i32
}
