//! Private elected Linux stdio only. This mode cannot open current Git state,
//! receive permission from protocol documents, or mutate a historical record.
#![cfg(target_os = "linux")]

use relai_managed_custody::offer::consume_verified_owner_envelope;
use crate::released_owned_review_replay::{ReviewReplayPin, verify_review_checkpoint};
use crate::{mcp, protocol};
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

#[path = "owned_review_replay_custody.rs"]
mod custody;
use custody::ClosedReview;

const SCHEMA: &str = "relai-owner-review-replay-v1";
const OFFER: libc::c_int = 3;
const WORKSPACE: libc::c_int = 4;
const CHECKPOINT_DIRECTORY: libc::c_int = 5;
const RECORD: libc::c_int = 6;
const FIELDS: [&str; 6] = [
    "schema",
    "workspace",
    "workspaceKey",
    "checkpointId",
    "rawSha256",
    "payloadSha256",
];

fn refused() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Owned review replay unavailable.",
    )
}

fn parent() -> libc::pid_t {
    // SAFETY: process identity query with no argument or memory access.
    unsafe { libc::getppid() }
}

fn hex(value: &str, n: usize) -> bool {
    value.len() == n
        && value
            .bytes()
            .all(|x| x.is_ascii_digit() || (b'a'..=b'f').contains(&x))
}
fn identity(value: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
fn digest(value: &str) -> io::Result<[u8; 32]> {
    if !hex(value, 64) {
        return Err(refused());
    }
    let mut result = [0_u8; 32];
    for (i, byte) in result.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[i * 2..i * 2 + 2], 16).map_err(|_| refused())?;
    }
    Ok(result)
}

struct Claim {
    workspace: String,
    workspace_key: String,
    checkpoint_id: String,
    raw_sha256: [u8; 32],
    payload_sha256: [u8; 32],
}
impl Claim {
    fn parse(raw: &[u8]) -> io::Result<Self> {
        let v: Value = serde_json::from_slice(raw).map_err(|_| refused())?;
        if serde_json::to_vec(&v).map_err(|_| refused())? != raw {
            return Err(refused());
        }
        let obj = v.as_object().ok_or_else(refused)?;
        if obj.len() != FIELDS.len() || !FIELDS.iter().all(|field| obj.contains_key(*field)) {
            return Err(refused());
        }
        let s = |k: &str| obj.get(k).and_then(Value::as_str).ok_or_else(refused);
        let workspace = s("workspace")?;
        let key = s("workspaceKey")?;
        let checkpoint = s("checkpointId")?;
        if s("schema")? != SCHEMA
            || !identity(workspace, 1, 64)
            || !hex(key, 32)
            || !checkpoint
                .strip_prefix("review_")
                .is_some_and(|suffix| identity(suffix, 24, 160))
        {
            return Err(refused());
        }
        Ok(Self {
            workspace: workspace.to_owned(),
            workspace_key: key.to_owned(),
            checkpoint_id: checkpoint.to_owned(),
            raw_sha256: digest(s("rawSha256")?)?,
            payload_sha256: digest(s("payloadSha256")?)?,
        })
    }
    fn matches(&self, args: &Value) -> bool {
        args.as_object().is_some_and(|m| m.len() == 3)
            && args["action"] == "replay"
            && args["workspace"].as_str() == Some(self.workspace.as_str())
            && args["checkpointId"].as_str() == Some(self.checkpoint_id.as_str())
    }
    fn tool(&self) -> Value {
        json!({
            "name":"relai_changes","title":"Replay One Saved Git Review",
            "description":"Read one independently approved historical review. Does not inspect current Git state or change any files.",
            "inputSchema":{"type":"object","additionalProperties":false,
             "required":["action","workspace","checkpointId"],
             "properties":{"action":{"const":"replay"},"workspace":{"const":self.workspace},
                           "checkpointId":{"type":"string","minLength":31,"maxLength":167}}},
            "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}
        })
    }
}

/// # Safety
/// Only an exact fresh private exec may pass exclusive inherited fixed FDs:
/// 3 same-UID direct parent end, 4 workspace dir, 5 checkpoint dir, 6 record.
/// No generic host process, normal dashboard, network adapter or another user
/// of those raw descriptor numbers may own this entry.
pub unsafe fn run_inherited() -> io::Result<()> {
    let expected_parent = parent();
    if expected_parent <= 1 {
        return Err(refused());
    }
    for n in [OFFER, WORKSPACE, CHECKPOINT_DIRECTORY, RECORD] {
        // SAFETY: guarded fresh private process; O_CLOEXEC after adoption
        // prevents transfer to any later children even though none are used here.
        let flags = unsafe { libc::fcntl(n, libc::F_GETFD) };
        if flags < 0 || unsafe { libc::fcntl(n, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0 {
            return Err(refused());
        }
    }
    // SAFETY: each raw descriptor is transferred exactly once under this
    // entry's exclusive fresh process contract and all fixed slots exist.
    let (peer, workspace, checkpoint_directory, record) = unsafe {
        (
            UnixStream::from(OwnedFd::from_raw_fd(OFFER)),
            OwnedFd::from_raw_fd(WORKSPACE),
            OwnedFd::from_raw_fd(CHECKPOINT_DIRECTORY),
            OwnedFd::from_raw_fd(RECORD),
        )
    };
    let raw = consume_verified_owner_envelope(peer).map_err(|_| refused())?;
    let claim = Claim::parse(raw.as_bytes())?;
    let deadline = Instant::now() + Duration::from_secs(90);
    let live = || parent() == expected_parent && Instant::now() < deadline;
    let custody = ClosedReview::from_owner(
        workspace,
        checkpoint_directory,
        record,
        &claim.checkpoint_id,
        &claim.workspace_key,
        claim.raw_sha256,
        &live,
    )
    .map_err(|_| refused())?;
    let mut spent = false;
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut line = Vec::new();
    for _ in 0..48 {
        line.clear();
        let n = (&mut input)
            .take(mcp::MAX_FRAME + 1)
            .read_until(b'\n', &mut line)?;
        if n == 0 || (n as u64 <= mcp::MAX_FRAME && !line.ends_with(b"\n")) {
            return Ok(());
        }
        if n as u64 > mcp::MAX_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "MCP frame exceeds one MiB",
            ));
        }
        let res = match serde_json::from_slice::<Value>(&line) {
            Ok(request) => {
                let id = match mcp::validate_stdio(&request) {
                    Ok(Some(id)) => id,
                    Ok(None) => continue,
                    Err(e) => {
                        if !write(&mut output, &e)? {
                            break;
                        }
                        continue;
                    }
                };
                let mut method = match request["method"].as_str().unwrap_or("") {
                    "server/discover" => json!({"supportedVersions":[protocol::VERSION],
                        "capabilities":{"tools":{"listChanged":false}},
                        "instructions":"Read one independently approved saved Git review; no current Git or write authority."}),
                    "tools/list" => {
                        json!({"tools":if live()&&!spent{vec![claim.tool()]}else{Vec::new()}})
                    }
                    "tools/call" if request["params"]["name"] == "relai_changes" => {
                        let args = &request["params"]["arguments"];
                        let result = if !spent && live() && claim.matches(args) {
                            spent = true;
                            custody
                                .with_record(|computed_key, old_bytes| {
                                    if computed_key != claim.workspace_key {
                                        return None;
                                    }
                                    let pin = ReviewReplayPin {
                                        checkpoint_id: &claim.checkpoint_id,
                                        workspace_alias: &claim.workspace,
                                        workspace_key: computed_key,
                                        raw_sha256: claim.raw_sha256,
                                        payload_sha256: claim.payload_sha256,
                                    };
                                    verify_review_checkpoint(old_bytes, &pin).ok()
                                })
                                .ok()
                                .flatten()
                                .filter(|_| live())
                        } else {
                            None
                        };
                        match result {
                            Some(v) if v["ok"] == true => {
                                json!({"content":[{"type":"text","text":"The approved saved Git review was read."}],"structuredContent":v,"isError":false})
                            }
                            _ => {
                                json!({"content":[{"type":"text","text":"Owned review replay unavailable."}],
                       "structuredContent":{"ok":false,"error":"Owned review replay unavailable."},"isError":true})
                            }
                        }
                    }
                    _ => {
                        if !write(
                            &mut output,
                            &mcp::error(id, -32601, "Method not found", None),
                        )? {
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
        if !write(&mut output, &res)? {
            break;
        }
    }
    Ok(())
}

fn write(out: &mut impl Write, v: &Value) -> io::Result<bool> {
    let output = serde_json::to_vec(v).map_err(io::Error::other)?;
    if output.len() > mcp::MAX_FRAME as usize {
        return Err(refused());
    }
    match out
        .write_all(&output)
        .and_then(|()| out.write_all(b"\n"))
        .and_then(|()| out.flush())
    {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(false),
        Err(e) => Err(e),
    }
}
