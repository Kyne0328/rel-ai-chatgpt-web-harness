//! Separate, opt-in, normal Linux stdio. No config load, HTTP or existing grants.
//! This file must be wired explicitly under the normal service's exact CLI match.
#![cfg(target_os = "linux")]

use crate::managed_edit_session::ManagedEditSession;
use relai_managed_custody::offer;
use crate::{mcp, protocol};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{self, BufRead, Read, Write},
    os::fd::{FromRawFd, OwnedFd},
    os::unix::net::UnixStream,
    time::{SystemTime, UNIX_EPOCH},
};

const OFFER: libc::c_int = 3;
const ROOT: libc::c_int = 4;
const RECEIPTS: libc::c_int = 5;
const MAX_CALLS: usize = 64;

fn unavailable() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Owned exact edit unavailable.",
    )
}

/// Immediately adopt a private startup socket and owned root directory as
/// distinct inherited FDs. Does not accept descriptors via tool messages.
///
/// # Safety
/// Invoke once at the start of the normal child process on exact private
/// owned-startup flag, before any other thread/lib/stdio can own FD 3, 4, or 5.
pub unsafe fn run_inherited() -> io::Result<()> {
    for n in [OFFER, ROOT, RECEIPTS] {
        // SAFETY: test and set FD_CLOEXEC without owning a Rust object yet;
        // sole startup call under the documented startup invariant.
        let flags = unsafe { libc::fcntl(n, libc::F_GETFD) };
        if flags < 0 || unsafe { libc::fcntl(n, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0 {
            return Err(unavailable());
        }
    }
    // SAFETY: private exact launch explicitly owns both open FD slots.
    let offer = UnixStream::from(unsafe { OwnedFd::from_raw_fd(OFFER) });
    let root = File::from(unsafe { OwnedFd::from_raw_fd(ROOT) });
    let receipts = File::from(unsafe { OwnedFd::from_raw_fd(RECEIPTS) });
    let claim = offer::consume_one(offer).map_err(|_| unavailable())?;
    let mut scope = ManagedEditSession::attach(root, receipts, claim).ok_or_else(unavailable)?;
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut row = Vec::new();
    for _ in 0..MAX_CALLS {
        row.clear();
        let len = (&mut input)
            .take(mcp::MAX_FRAME + 1)
            .read_until(b'\n', &mut row)?;
        if len == 0 {
            return Ok(());
        }
        if len as u64 > mcp::MAX_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "MCP frame exceeds one MiB",
            ));
        }
        if !row.ends_with(b"\n") {
            return Ok(());
        }
        let (response, preview) = match serde_json::from_slice::<Value>(&row) {
            Ok(call) => reply(&mut scope, &call),
            Err(_) => (
                Some(mcp::error(&Value::Null, -32700, "Parse error", None)),
                false,
            ),
        };
        if let Some(body) = response {
            let bytes = serde_json::to_vec(&body).map_err(io::Error::other)?;
            match output
                .write_all(&bytes)
                .and_then(|()| output.write_all(b"\n"))
                .and_then(|()| output.flush())
            {
                Ok(()) => {
                    if preview {
                        let _ = scope.note_preview_delivered();
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::BrokenPipe => return Ok(()),
                Err(e) => return Err(e),
            }
        }
    }
    Ok(())
}

fn op() -> Option<String> {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis();
    const K: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut code = Vec::new();
    let mut n = time;
    loop {
        code.push(K[(n % 36) as usize]);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    code.reverse();
    let code = String::from_utf8(code).ok()?;
    let mut salt = [0_u8; 6];
    getrandom::fill(&mut salt).ok()?;
    let salt = salt
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect::<Vec<_>>()
        .join("");
    Some(format!("op_{code}_{salt}"))
}

fn reply(scope: &mut ManagedEditSession, message: &Value) -> (Option<Value>, bool) {
    // Must reuse exact normal LLC framing/auth-independent protocol validation;
    // wrapper needs only validate_stdio made crate-visible, no behavior change.
    let id = match mcp::validate_stdio(message) {
        Ok(Some(id)) => id,
        Ok(None) => return (None, false),
        Err(e) => return (Some(e), false),
    };
    let mut preview = false;
    let mut result = match message["method"].as_str().unwrap_or_default() {
        "server/discover" => json!({
            "supportedVersions":[protocol::VERSION],
            "capabilities":{"tools":{"listChanged":false}},
            "instructions":"Only the exact owner-authorized managed file edit tool is available on this local connection."
        }),
        "tools/list" => json!({"tools":scope.tool().into_iter().collect::<Vec<_>>()}),
        "tools/call"
            if message["params"]["name"].as_str() == Some("relai_edit")
                && message["params"]["arguments"].is_object() =>
        {
            let Some(rid) = op() else {
                return (Some(mcp::error(id, -32603, "Unavailable", None)), false);
            };
            let r = scope.request(&message["params"]["arguments"], &rid);
            preview = r.preview_receipt_pending;
            let ok = r.value["ok"].as_bool() == Some(true);
            json!({"structuredContent":r.value,"isError":!ok,"content":[{"type":"text",
                "text":if ok && preview {"Rel.AI edit preview succeeded."} else if ok {"Rel.AI exact edit applied and verified."} else {"Rel.AI exact edit returned a scoped result."}}]})
        }
        _ => {
            return (
                Some(mcp::error(id, -32601, "Method not found", None)),
                false,
            );
        }
    };
    // Preserve the normal protocol version without introducing an application
    // session or implying equivalence to the broad released tool registry.
    result["_meta"] = json!({(mcp::VERSION_KEY):protocol::VERSION});
    (
        Some(json!({"jsonrpc":"2.0","id":id,"result":result})),
        preview,
    )
}
