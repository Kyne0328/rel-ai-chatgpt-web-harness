//! Linux real stdin/stdout framing for one privately approved index restore.
//! This entry does not load config, inherit a write grant, or touch HTTP.
#![cfg(target_os = "linux")]

use crate::owner_restore_admission::{self, ApprovedRestore, Denied, IssuedRestore};
use crate::{mcp, protocol};
use serde_json::{Value, json};
use std::fs::File;
use std::io::{self, BufRead, Read, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;

const OFFER: libc::c_int = 3;
const ROOT: libc::c_int = 4;
const MAX_CALLS: u8 = 48;

fn unavailable() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Owned index restore unavailable.",
    )
}

/// Run only after an exact owner-restore CLI opt-in. A mount must bind an
/// already admitted, ordinary, synthetic/managed local root to the issued
/// index proof. It receives no path from stderr/stdout, config or MCP.
pub(crate) trait RestoreMount: Sized {
    fn attach(root: File, claim: &IssuedRestore) -> Result<Self, Denied>;
    fn restore(&mut self, grant: ApprovedRestore<'_>) -> Result<Value, Denied>;
}

/// # Safety
/// Execute only once as a fresh process on its exact review opt-in, before any
/// other possible user of inherited FD 3/4, not a sibling mode/environment.
pub(crate) unsafe fn run_inherited<M: RestoreMount>() -> io::Result<()> {
    for n in [OFFER, ROOT] {
        // SAFETY: no other owner exists at this exact private launch point.
        let mask = unsafe { libc::fcntl(n, libc::F_GETFD) };
        if mask < 0 || unsafe { libc::fcntl(n, libc::F_SETFD, mask | libc::FD_CLOEXEC) } < 0 {
            return Err(unavailable());
        }
    }
    // SAFETY: the verified entry exclusively owns these separate inherited slots.
    let offer = UnixStream::from(unsafe { OwnedFd::from_raw_fd(OFFER) });
    let root = File::from(unsafe { OwnedFd::from_raw_fd(ROOT) });
    let mut connection = owner_restore_admission::adopt(offer).map_err(|_| unavailable())?;
    let mut mount =
        M::attach(root, connection.offer().ok_or_else(unavailable)?).map_err(|_| unavailable())?;
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut line = Vec::new();
    for _ in 0..MAX_CALLS {
        line.clear();
        let n = (&mut input)
            .take(mcp::MAX_FRAME + 1)
            .read_until(b'\n', &mut line)?;
        if n == 0 {
            return Ok(());
        }
        if n as u64 > mcp::MAX_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "MCP frame exceeds one MiB",
            ));
        }
        if !line.ends_with(b"\n") {
            return Ok(());
        }
        let result = match serde_json::from_slice::<Value>(&line) {
            Ok(request) => {
                let id = match mcp::validate_stdio(&request) {
                    Ok(Some(id)) => id,
                    Ok(None) => continue,
                    Err(value) => {
                        if !write(&mut output, &value)? {
                            break;
                        }
                        continue;
                    }
                };
                let mut method = match request["method"].as_str().unwrap_or("") {
                    "server/discover" => json!({"supportedVersions":[protocol::VERSION],
                    "capabilities":{"tools":{"listChanged":false}},
                    "instructions":"One expressly approved worktree restore from the exact Git index. No staging, HEAD restore, command or other file authority."}),
                    "tools/list" => {
                        json!({"tools":connection.tool().into_iter().collect::<Vec<_>>()})
                    }
                    "tools/call" if request["params"]["name"] == "relai_changes" => {
                        match connection
                            .take(&request["params"]["arguments"])
                            .and_then(|grant| mount.restore(grant))
                        {
                            Ok(v) => {
                                let success = v["ok"] == true;
                                json!({"content":[{"type":"text","text":if success {"Index restore returned a verified result."} else {"Index restore returned an unsuccessful result. Do not retry an uncertain apply."}}],
                         "isError":!success,"structuredContent":v})
                            }
                            _ => {
                                json!({"content":[{"type":"text","text":"Exact index restore unavailable."}],
                         "isError":true,"structuredContent":{"ok":false,"error":"Exact index restore unavailable."}})
                            }
                        }
                    }
                    _ => {
                        let bad = mcp::error(id, -32601, "Method not found", None);
                        if !write(&mut output, &bad)? {
                            break;
                        }
                        continue;
                    }
                };
                method["_meta"] = json!({(mcp::VERSION_KEY):protocol::VERSION});
                json!({"jsonrpc":"2.0","id":id,"result":method})
            }
            Err(_) => mcp::error(&Value::Null, -32700, "Parse error", None),
        };
        if !write(&mut output, &result)? {
            break;
        }
    }
    Ok(())
}
fn write(out: &mut impl Write, v: &Value) -> io::Result<bool> {
    let bytes = serde_json::to_vec(v).map_err(io::Error::other)?;
    match out
        .write_all(&bytes)
        .and_then(|()| out.write_all(b"\n"))
        .and_then(|()| out.flush())
    {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(false),
        Err(e) => Err(e),
    }
}

/// Start the index-restore-only normal service hook on its exact Linux startup mode.
///
/// # Safety
/// The private launcher exclusively transfers a verified local owner socket
/// and managed-root descriptor in slots 3 and 4 on the fresh process.
pub unsafe fn run_local_index_restore() -> io::Result<()> {
    // SAFETY: forwarded fresh-process inherited descriptor ownership.
    unsafe { run_inherited::<crate::owned_index_restore_session::OwnedIndexRestoreSession>() }
}
