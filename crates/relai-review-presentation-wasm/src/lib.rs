//! Import-free bridge for already-admitted review presentation inputs.
//! It neither opens paths nor sees repository state, grants, hashes or Git.
#![cfg(any(test, target_arch = "wasm32"))]

use relai_review_presentation::{
    BUDGET_EXHAUSTED, DisplayLabel, MAX_DIFF_BYTES, ReviewLimit, Untracked, UntrackedStep,
    clip_prefix, clip_text, next_untracked,
};
use std::{fmt, fmt::Write, str};

const LABEL_BYTES: usize = 512 * 3;
const LIMIT_TEXT_BYTES: usize = 24;
const INPUT_CAP: usize = MAX_DIFF_BYTES + LIMIT_TEXT_BYTES;
const OUTPUT_CAP: usize = MAX_DIFF_BYTES + 128;

#[derive(Debug, PartialEq, Eq)]
struct ResultValue {
    value: usize,
    truncated: bool,
}

struct Output<'a> {
    buf: &'a mut [u8],
    written: usize,
}

impl Write for Output<'_> {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        let end = self.written.checked_add(value.len()).ok_or(fmt::Error)?;
        self.buf
            .get_mut(self.written..end)
            .ok_or(fmt::Error)?
            .copy_from_slice(value.as_bytes());
        self.written = end;
        Ok(())
    }
}

fn render_run(
    op: u32,
    remaining: usize,
    pieces: (&[u8], &[u8]),
    flags: u32,
    out: &mut Output<'_>,
) -> Option<ResultValue> {
    let (first, second) = pieces;
    if remaining > MAX_DIFF_BYTES || first.len().checked_add(second.len())? > INPUT_CAP {
        return None;
    }
    let only_label = matches!(op, 0 | 1)
        && !first.is_empty()
        && first.len() <= LABEL_BYTES
        && (op == 1 || second.is_empty());
    let truncated = match op {
        0 | 1 if only_label && flags <= op => {
            let UntrackedStep::Read(budget) = next_untracked(remaining)? else {
                return None;
            };
            let label = DisplayLabel::new(str::from_utf8(first).ok()?)?;
            if op == 0 {
                return Some(ResultValue {
                    value: budget.prefix_ceiling(label),
                    truncated: false,
                });
            }
            let mut fits = true;
            let rendered = budget.render(
                Untracked::Captured {
                    label,
                    bytes: second,
                    incomplete: flags == 1,
                },
                |text| fits = out.write_str(text).is_ok() && fits,
            )?;
            if !fits || rendered.bytes != out.written {
                return None;
            }
            rendered.truncated
        }
        2 if flags == 0 && first.is_empty() && second.is_empty() => {
            let UntrackedStep::Read(budget) = next_untracked(remaining)? else {
                return None;
            };
            let mut fits = true;
            let rendered = budget.render(Untracked::Unavailable, |text| {
                fits = out.write_str(text).is_ok() && fits;
            })?;
            if !fits || rendered.bytes != out.written {
                return None;
            }
            rendered.truncated
        }
        3 if flags == 0 && first.is_empty() && second.is_empty() => {
            if next_untracked(remaining)? != UntrackedStep::Exhausted {
                return None;
            }
            out.write_str(BUDGET_EXHAUSTED).ok()?;
            true
        }
        4 if flags <= 1 && first.len() <= remaining && second.len() <= LIMIT_TEXT_BYTES => {
            let label = str::from_utf8(second).ok()?;
            let limit = ReviewLimit::decimal(remaining, label)?;
            let prefix = str::from_utf8(first).ok()?;
            let clip = if flags == 1 {
                clip_prefix(prefix, limit)?
            } else {
                clip_text(prefix, limit)
            };
            out.write_str(clip.prefix).ok()?;
            if let Some(marker) = clip.marker {
                write!(out, "{marker}").ok()?;
                true
            } else {
                false
            }
        }
        _ => return None,
    };
    Some(ResultValue {
        value: out.written,
        truncated,
    })
}

#[cfg(all(
    target_arch = "wasm32",
    target_os = "unknown",
    not(target_feature = "atomics")
))]
mod wasm {
    use super::{INPUT_CAP, OUTPUT_CAP, Output, render_run};
    use core::{ptr, slice};

    static mut INPUT: [u8; INPUT_CAP] = [0; INPUT_CAP];
    static mut OUTPUT: [u8; OUTPUT_CAP] = [0; OUTPUT_CAP];
    static mut LAST_WRITTEN: usize = 0;
    static mut TRUNCATED: u32 = 0;

    #[unsafe(no_mangle)]
    pub extern "C" fn abi_version() -> u32 {
        1
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn input_ptr() -> u32 {
        (&raw mut INPUT).cast::<u8>() as u32
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn output_ptr() -> u32 {
        (&raw mut OUTPUT).cast::<u8>() as u32
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn result_flags() -> u32 {
        // SAFETY: all entry points are synchronous and Wasm memory cannot
        // be shared, grow beyond the declared bound, or call into the host.
        unsafe { (&raw const TRUNCATED).read() }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn run(op: u32, remaining: u32, len1: u32, len2: u32, flags: u32) -> i32 {
        let len1 = len1 as usize;
        let len2 = len2 as usize;
        let src = (&raw mut INPUT).cast::<u8>();
        let dst = (&raw mut OUTPUT).cast::<u8>();
        // SAFETY: these are distinct byte arrays with fixed bounds. No Rust
        // references persist between calls. No host access is possible while
        // run executes: the module has no imports and memory is not shared.
        unsafe {
            ptr::write_bytes(dst, 0, (&raw const LAST_WRITTEN).read());
            (&raw mut LAST_WRITTEN).write(0);
            (&raw mut TRUNCATED).write(0);
            let Some(total) = len1.checked_add(len2).filter(|&n| n <= INPUT_CAP) else {
                return -1;
            };
            let (result, written) = {
                let (first, second) = slice::from_raw_parts(src, total).split_at(len1);
                let mut out = Output {
                    buf: slice::from_raw_parts_mut(dst, OUTPUT_CAP),
                    written: 0,
                };
                let result = render_run(op, remaining as usize, (first, second), flags, &mut out);
                (result, out.written)
            };
            ptr::write_bytes(src, 0, total);
            match result {
                Some(value) => {
                    (&raw mut LAST_WRITTEN).write(written);
                    (&raw mut TRUNCATED).write(u32::from(value.truncated));
                    value.value as i32
                }
                None => {
                    ptr::write_bytes(dst, 0, written);
                    -1
                }
            }
        }
    }
}

#[cfg(all(
    target_arch = "wasm32",
    any(not(target_os = "unknown"), target_feature = "atomics")
))]
compile_error!("review presentation requires unshared wasm32-unknown-unknown memory");

#[cfg(test)]
mod tests;
