//! Normal Process Write: only byte counts, handle-free process facts and
//! the successful writer acknowledgment cross this private channel. Neither
//! the input string nor a PTY/pipe capability ever leaves its live manager.
use super::*;
use crate::installed_action_protocol::EffectChannel;
use std::io::{Read, Write};

const STALE: &str = "PROCESS_WRITE_UNAVAILABLE";

pub(super) struct ProcessWrite {
    scope: ProcessScope,
    process_id: String,
    bytes: Option<u64>,
    columns: Option<u16>,
    rows: Option<u16>,
}

impl ProcessWrite {
    pub(super) fn parse(
        args: &Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
        connector: bool,
    ) -> Result<Self, &'static str> {
        if args.get("action").and_then(Value::as_str) != Some("write")
            || args.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "action"
                        | "workspace"
                        | "work_id"
                        | "independent"
                        | "processId"
                        | "inputBytes"
                        | "columns"
                        | "rows"
                )
            })
        {
            return Err(INVALID);
        }
        let scope = ProcessScope::parse(args, principal, aliases, connector)?;
        let process_id = args
            .get("processId")
            .and_then(Value::as_str)
            .filter(|id| (1..=200).contains(&id.encode_utf16().count()))
            .map(trim)
            .ok_or(INVALID)?;
        let suffix = process_id.strip_prefix("proc_").ok_or(INVALID)?;
        if !(20..=160).contains(&suffix.len())
            || !suffix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(INVALID);
        }
        let dimension = |key: &str| {
            args.get(key)
                .map(|v| {
                    v.as_f64()
                        .filter(|n| (1.0..=1000.0).contains(n))
                        .map(|n| n.floor() as u16)
                        .ok_or(INVALID)
                })
                .transpose()
        };
        Ok(Self {
            scope,
            process_id: process_id.to_owned(),
            bytes: args
                .get("inputBytes")
                .map(|v| v.as_u64().ok_or(INVALID))
                .transpose()?,
            columns: dimension("columns")?,
            rows: dimension("rows")?,
        })
    }

    pub(super) fn call(&self, roster: Roster, channel: &mut dyn EffectChannel) -> ActionResult {
        let Roster { header, rows } = roster;
        let workspace = self.scope.authorized_workspace(&header)?;
        let [row] = rows.as_slice() else {
            return Err(STALE);
        };
        if row.process_id != self.process_id {
            return Err(STALE);
        }
        self.scope.admit_record(row, workspace)?;
        // A taskless, authorized recovery is allowed. A different explicitly
        // supplied Work can read the process but must never write to it.
        let owner = trim(&row.work_session_id);
        if !self.scope.work_id.is_empty() && !owner.is_empty() && self.scope.work_id != owner {
            return Err("PROCESS_SESSION_MISMATCH");
        }
        if !matches!(row.status.as_str(), "starting" | "running") {
            return Err("PROCESS_INPUT_CLOSED");
        }
        if self.bytes.is_some_and(|n| n > 1024 * 1024) {
            return Err("PROCESS_INPUT_TOO_LARGE");
        }
        let resize = match (self.columns, self.rows) {
            (None, None) if self.bytes.is_none() => return Err("PROCESS_INPUT_REQUIRED"),
            (None, None) => None,
            _ if !row.pty => return Err("PROCESS_RESIZE_NOT_PTY"),
            (Some(columns), Some(rows)) => Some([columns, rows]),
            _ => return Err("PROCESS_RESIZE_INCOMPLETE"),
        };
        header.fresh().map_err(|_| STALE)?;
        // A single command binds the exact observed object and covers both
        // the optional resize and the subsequent optional input, in order.
        let status = channel.process_write(json!({"processId":self.process_id,
            "revision":header.revision,"inputBytes":self.bytes,"resize":resize}))?;
        let status = status
            .as_str()
            .filter(|s| phase(s).is_some())
            .ok_or(STALE)?;
        let mut result = json!({"ok":true,"processId":self.process_id,
            "acceptedBytes":self.bytes.unwrap_or(0),"status":status});
        if let Some([columns, rows]) = resize {
            result["resized"] = json!(true);
            result["columns"] = json!(columns);
            result["rows"] = json!(rows);
        }
        Ok(result)
    }
}

impl LiveReadProfile {
    pub fn prepare_installed_process_write(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
        connector: bool,
    ) -> Result<InstalledAction, &'static str> {
        let write = ProcessWrite::parse(&args, principal, aliases, connector)?;
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope: InstalledPreparedScope {
                workspace_alias: write.scope.workspace.clone(),
                work_id: (!write.scope.work_id.is_empty()).then(|| write.scope.work_id.clone()),
                work_phase: WorkPhase::Host,
                clear_revision: None,
            },
            execute: Box::new(move |_, channel| {
                self.with_verified_state(|_, _, _| {
                    channel.started()?;
                    write.call(channel.process_roster()?, channel)
                })
            }),
        }))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Ack {
    version: u8,
    request_id: String,
    process_write_status: String,
}

/// An EOF-terminated single acknowledgment only. There is no resend, even
/// if the owner disappears between delivery and the public response.
pub(crate) fn deliver(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    plan: Value,
) -> ActionResult {
    let packet = json!({"version":VERSION,"requestId":id,"processWrite":plan});
    if !crate::frames::write_stdio_reply(output, &packet, true).map_err(|_| STALE)? {
        return Err(STALE);
    }
    let mut bytes = Vec::new();
    input
        .by_ref()
        .take(513)
        .read_to_end(&mut bytes)
        .map_err(|_| STALE)?;
    if bytes.len() > 512
        || bytes.pop() != Some(b'\n')
        || bytes.contains(&b'\n')
        || bytes.contains(&b'\r')
    {
        return Err(STALE);
    }
    let ack: Ack = serde_json::from_slice(&bytes).map_err(|_| STALE)?;
    if ack.version != VERSION || ack.request_id != id || phase(&ack.process_write_status).is_none()
    {
        return Err(STALE);
    }
    Ok(Value::String(ack.process_write_status))
}
