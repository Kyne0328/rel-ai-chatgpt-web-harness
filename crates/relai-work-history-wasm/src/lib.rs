//! Synchronous wasm32 bridge for authorized Work History display fields.
//! A frame is one row: `[length, UTF-16 units...]` repeated in receipt order.
//! Also classifies scalar observations from existing read-only Exec receipts.
//! No cursor, workspace, record, process, or system capability enters the ABI.

#![cfg(any(test, target_arch = "wasm32"))]

use relai_work_history::{
    ACTIVITY_SUMMARY_UTF8_CAP as SUMMARY, ActivityRow, SHORT_UTF8_CAP as SHORT,
    TASK_TITLE_UTF8_CAP as TITLE, TaskRow, project_activity, project_task,
};

const MAX_WORDS: usize = 2048;
const TASK: u32 = 0;
const ACTIVITY: u32 = 1;
const TASK_CAPS: [usize; 6] = [SHORT, TITLE, SHORT, SHORT, SHORT, SHORT];
const ACTIVITY_CAPS: [usize; 8] = [SHORT, SHORT, SHORT, SHORT, SHORT, SHORT, SUMMARY, SHORT];
const _: () = assert!(5 * (SHORT + 2) + (TITLE + 2) <= MAX_WORDS);
const _: () = assert!(7 * (SHORT + 2) + (SUMMARY + 2) <= MAX_WORDS);

fn unpack<const N: usize>(mut frame: &[u16], caps: [usize; N]) -> Option<[&[u16]; N]> {
    let mut fields = [&[][..]; N];
    for (field, cap) in fields.iter_mut().zip(caps) {
        let (&len, tail) = frame.split_first()?;
        if usize::from(len) > cap + 1 {
            return None;
        }
        (*field, frame) = tail.split_at_checked(len.into())?;
    }
    frame.is_empty().then_some(fields)
}

fn pack<const N: usize>(mut frame: &mut [u16], fields: [&[u16]; N]) -> Option<usize> {
    let capacity = frame.len();
    for field in fields {
        let (prefix, tail) = frame.split_first_mut()?;
        let (target, remaining) = tail.split_at_mut_checked(field.len())?;
        *prefix = u16::try_from(field.len()).ok()?;
        target.copy_from_slice(field);
        frame = remaining;
    }
    Some(capacity - frame.len())
}

fn project_row(kind: u32, input: &[u16], out: &mut [u16; MAX_WORDS]) -> Option<usize> {
    if input.len() > MAX_WORDS {
        return None;
    }
    match kind {
        TASK => {
            let [work_id, title, status, updated_at, started_at, ended_at] =
                unpack(input, TASK_CAPS)?;
            let row = project_task(&TaskRow {
                work_id,
                title,
                status,
                updated_at,
                started_at,
                ended_at,
            })?;
            pack(
                out,
                [
                    &row.work_id,
                    &row.title,
                    &row.status,
                    &row.updated_at,
                    &row.started_at,
                    &row.ended_at,
                ],
            )
        }
        ACTIVITY => {
            let [
                event_id,
                operation_id,
                work_id,
                timestamp,
                tool,
                status,
                summary,
                error_code,
            ] = unpack(input, ACTIVITY_CAPS)?;
            let row = project_activity(&ActivityRow {
                event_id,
                operation_id,
                work_id,
                timestamp,
                tool,
                status,
                summary,
                error_code,
            })?;
            pack(
                out,
                [
                    &row.event_id,
                    &row.operation_id,
                    &row.work_id,
                    &row.timestamp,
                    &row.tool,
                    &row.status,
                    &row.summary,
                    &row.error_code,
                ],
            )
        }
        _ => None,
    }
}

#[cfg(all(
    target_arch = "wasm32",
    target_os = "unknown",
    not(target_feature = "atomics")
))]
mod wasm {
    use super::{MAX_WORDS, project_row};
    use core::ptr;

    // Only a singleton unshared linear memory exposes these distinct fixed arrays.
    // Wasm32 is little-endian. No Rust reference is formed to host-visible memory.
    static mut INPUT: [u16; MAX_WORDS] = [0; MAX_WORDS];
    static mut OUTPUT: [u16; MAX_WORDS] = [0; MAX_WORDS];

    #[unsafe(no_mangle)]
    pub extern "C" fn abi_version() -> u32 {
        1
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn recovery_step(cursor: u32, facts: u32) -> i32 {
        relai_work_summary::recovery_window::advance(cursor, facts).map_or(-1, |step| step as i32)
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn input_ptr() -> u32 {
        (&raw mut INPUT).cast::<u16>() as u32
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn output_ptr() -> u32 {
        (&raw mut OUTPUT).cast::<u16>() as u32
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn exec_receipt(exit_code: f64, observed: u32) -> i32 {
        relai_process_records::exec_receipt::project(exit_code, observed)
            .map_or(-1, |receipt| receipt.word() as i32)
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn project(kind: u32, words: u32) -> u32 {
        let mut input = [0_u16; MAX_WORDS];
        let words = words as usize;
        let valid = words <= MAX_WORDS;
        let source = (&raw mut INPUT).cast::<u16>();
        let target = (&raw mut OUTPUT).cast::<u16>();
        // SAFETY: each ptr names a distinct aligned 2048-word static, and the
        // local array is separate. We only copy the admitted length. Execution
        // uses unshared wasm memory and cannot yield or call back into JS.
        unsafe {
            ptr::write_bytes(target, 0, MAX_WORDS);
            if valid {
                ptr::copy_nonoverlapping(source, input.as_mut_ptr(), words);
            }
            ptr::write_bytes(source, 0, MAX_WORDS);
        }
        if !valid {
            return 0;
        }
        let mut out = [0_u16; MAX_WORDS];
        let Some(written) = project_row(kind, &input[..words], &mut out) else {
            return 0;
        };
        // SAFETY: project_row returns at most the length of out, and target
        // names a distinct aligned static of the same length.
        unsafe { ptr::copy_nonoverlapping(out.as_ptr(), target, written) };
        written as u32
    }
}

#[cfg(all(
    target_arch = "wasm32",
    any(not(target_os = "unknown"), target_feature = "atomics")
))]
compile_error!("the Work History ABI requires unshared wasm32-unknown-unknown memory");

#[cfg(test)]
mod tests;
