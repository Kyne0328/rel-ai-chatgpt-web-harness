//! Private inherited-descriptor helper for ordinary reads, saved-review replay,
//! response receipts, process-list projections, and compact Work summaries.
//! It does not grant operations, select workspaces, open paths, or connect to services.

mod inherited_data;
mod probe_receipt;
mod process_list;
mod replay;
mod work_summary;

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
compile_error!("relai-mcp-read is only built for Linux x86-64");

use relai_ordinary_read::{Receipt, read_complete, read_window};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::{fd::FromRawFd, unix::fs::MetadataExt},
    process::ExitCode,
};

const FD: i32 = 3;
const VERSION: u8 = 6;
const REQUEST_CAP: usize = 256;
const RESPONSE_CAP: usize = 128 * 1024;

#[derive(Deserialize)]
#[serde(untagged)]
enum Request {
    Window(WindowRequest),
    Whole(WholeRequest),
    Replay(replay::Request),
    ProbeReceipt(probe_receipt::Request),
    ProcessList(process_list::Request),
    WorkSummary(#[serde(deserialize_with = "work_summary::from_map")] work_summary::Request),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct WindowRequest {
    version: u8,
    start_line: u64,
    end_line: u64,
    max_bytes: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct WholeRequest {
    version: u8,
    mode: WholeMode,
    max_bytes: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum WholeMode {
    Whole,
}

#[derive(Serialize)]
struct Response {
    version: u8,
    receipt: Receipt,
}

fn request(input: impl Read) -> Option<Request> {
    let mut bytes = Vec::new();
    input
        .take((REQUEST_CAP + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > REQUEST_CAP {
        return None;
    }
    let request: Request = serde_json::from_slice(&bytes).ok()?;
    let version = match &request {
        Request::Window(window) => window.version,
        Request::Whole(whole) => whole.version,
        Request::Replay(replay) => replay.version,
        Request::ProbeReceipt(probe_receipt) => probe_receipt.version,
        Request::ProcessList(process_list) => process_list.version,
        Request::WorkSummary(control) => control.version,
    };
    (version == VERSION).then_some(request)
}

fn admitted_input() -> Option<File> {
    // SAFETY: F_GETFL only observes the designated inherited descriptor.
    let flags = unsafe { libc::fcntl(FD, libc::F_GETFL) };
    if flags < 0 || flags & libc::O_ACCMODE != libc::O_RDONLY || flags & libc::O_PATH != 0 {
        return None;
    }
    // SAFETY: F_GETFL proved this descriptor is open; this single-threaded
    // process takes ownership once and neither opens files nor reassigns FDs.
    let file = unsafe { File::from_raw_fd(FD) };
    let observed = file.metadata().ok()?;
    (observed.is_file() && observed.nlink() != 0).then_some(file)
}

fn complete_file(file: &File, max_bytes: usize) -> Option<Receipt> {
    let receipt = read_complete(file, max_bytes).ok()?;
    (!receipt.truncated
        && receipt.line_range.is_none()
        && receipt.bytes == receipt.returned_bytes
        && receipt.bytes <= max_bytes)
        .then_some(receipt)
}

fn response() -> Option<Vec<u8>> {
    if std::env::args_os().nth(1).is_some() {
        return None;
    }
    let request = request(io::stdin().lock())?;
    let receipt = match request {
        Request::Window(window) => read_window(
            &admitted_input()?,
            window.start_line,
            window.end_line,
            window.max_bytes,
        )
        .ok()?,
        Request::Whole(WholeRequest {
            mode: WholeMode::Whole,
            max_bytes,
            ..
        }) => complete_file(&admitted_input()?, max_bytes)?,
        Request::Replay(control) => return replay::response(control),
        Request::ProbeReceipt(control) => return probe_receipt::response(control),
        Request::ProcessList(control) => return process_list::response(control),
        Request::WorkSummary(control) => return work_summary::response(control),
    };
    let mut json = serde_json::to_vec(&Response {
        version: VERSION,
        receipt,
    })
    .ok()?;
    if json.len() >= RESPONSE_CAP {
        return None;
    }
    json.push(b'\n');
    Some(json)
}

fn main() -> ExitCode {
    match response() {
        Some(bytes) if io::stdout().lock().write_all(&bytes).is_ok() => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}
