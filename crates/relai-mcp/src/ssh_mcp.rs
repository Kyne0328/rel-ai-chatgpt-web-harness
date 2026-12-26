//! Local projectless OpenSSH sessions, restricted to a configured executable
//! and exact approved host. Input/output remains in memory, never Activity.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, VecDeque},
    io::{Read, Write},
    net::IpAddr,
    path::Path,
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::Duration,
};

pub const NAME: &str = "relai_ssh";
const INVALID: &str = "SSH_INVALID_ARGUMENT";
const DENIED: &str = "SSH_ACCESS_DENIED";
const IO: &str = "SSH_IO_ERROR";
const MISSING: &str = "SSH_SESSION_NOT_FOUND";
const OWNER: &str = "local-stdio";
const MAX_OUTPUT: usize = 32 * 1024;
const MAX_INPUT: usize = 4096;
const MAX_SESSIONS: usize = 4;

struct Session {
    owner: &'static str,
    host: String,
    child: Box<dyn Child + Send + Sync>,
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    output: Receiver<Vec<u8>>,
    pending: VecDeque<u8>,
    bytes_received: u64,
    bytes_sent: u64,
}

impl Drop for Session {
    fn drop(&mut self) {
        // Kill the session owner, not an entire user-controlled process tree.
        // The private PTY child is never adopted from unrelated processes.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
pub struct Sessions {
    entries: HashMap<String, Session>,
}

impl Sessions {
    fn owned(&mut self, id: &str) -> Result<&mut Session, &'static str> {
        let session = self.entries.get_mut(id).ok_or(MISSING)?;
        if session.owner != OWNER {
            return Err(DENIED);
        }
        Ok(session)
    }

    fn open(
        &mut self,
        config: &Value,
        host: &str,
        user: &str,
        port: u16,
        cols: u16,
        rows: u16,
    ) -> Result<Value, &'static str> {
        if self.entries.len() >= MAX_SESSIONS {
            return Err("SSH_SESSION_LIMIT");
        }
        if !valid_host(host)
            || !valid_user(user)
            || port == 0
            || !(20..=300).contains(&cols)
            || !(5..=100).contains(&rows)
        {
            return Err(INVALID);
        }
        if !config["approvedHosts"]
            .as_array()
            .is_some_and(|hosts| hosts.iter().any(|h| h.as_str() == Some(host)))
        {
            return Err(DENIED);
        }
        let executable = config["executable"].as_str().ok_or(DENIED)?;
        if !Path::new(executable).is_absolute() || !Path::new(executable).is_file() {
            return Err(DENIED);
        }

        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(|_| IO)?;
        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|_| IO)?;
        let mut cmd = CommandBuilder::new(executable);
        // No password prompts or implicit host-key enrollment. The user's OS
        // SSH agent and existing trusted known_hosts provide credentials/trust.
        for arg in [
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
            "-oNumberOfPasswordPrompts=0",
            "-oConnectTimeout=10",
            "-tt",
            "-p",
        ] {
            cmd.arg(arg);
        }
        cmd.arg(port.to_string());
        cmd.arg("-l");
        cmd.arg(user);
        cmd.arg("--");
        cmd.arg(host);
        let mut child = pair.slave.spawn_command(cmd).map_err(|_| IO)?;
        drop(pair.slave);
        let mut reader = match pair.master.try_clone_reader() {
            Ok(reader) => reader,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(IO);
            }
        };
        let writer = match pair.master.take_writer() {
            Ok(writer) => writer,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(IO);
            }
        };
        let (sender, receiver) = mpsc::sync_channel(16);
        thread::spawn(move || {
            let mut bytes = [0u8; 4096];
            while let Ok(count) = reader.read(&mut bytes) {
                if count == 0 || sender.send(bytes[..count].to_vec()).is_err() {
                    break;
                }
            }
        });
        let session_id = format!("ssh_{:032x}", u128::from_be_bytes(random));
        self.entries.insert(
            session_id.clone(),
            Session {
                owner: OWNER,
                host: host.to_owned(),
                child,
                master: pair.master,
                writer,
                output: receiver,
                pending: VecDeque::new(),
                bytes_received: 0,
                bytes_sent: 0,
            },
        );
        Ok(json!({"ok":true,"sessionId":session_id,"host":host,"port":port,"status":"started"}))
    }

    fn status(&mut self, id: &str) -> Result<Value, &'static str> {
        let session = self.owned(id)?;
        let status = match session.child.try_wait().map_err(|_| IO)? {
            Some(exit) => json!({"state":"exited","exitCode":exit.exit_code()}),
            None => json!({"state":"running"}),
        };
        Ok(
            json!({"ok":true,"sessionId":id,"host":session.host,"process":status,
            "bytesReceived":session.bytes_received,"bytesSent":session.bytes_sent}),
        )
    }

    fn read(&mut self, id: &str, limit: usize, wait_ms: u64) -> Result<Value, &'static str> {
        if !(1..=MAX_OUTPUT).contains(&limit) || wait_ms > 2000 {
            return Err(INVALID);
        }
        let session = self.owned(id)?;
        if session.pending.is_empty() && wait_ms > 0 {
            match session.output.recv_timeout(Duration::from_millis(wait_ms)) {
                Ok(bytes) => session.pending.extend(bytes),
                Err(RecvTimeoutError::Disconnected | RecvTimeoutError::Timeout) => {}
            }
        }
        while session.pending.len() < limit {
            match session.output.try_recv() {
                Ok(bytes) => session.pending.extend(bytes),
                Err(_) => break,
            }
        }
        let count = session.pending.len().min(limit);
        let bytes = (0..count)
            .filter_map(|_| session.pending.pop_front())
            .collect::<Vec<u8>>();
        session.bytes_received = session.bytes_received.saturating_add(count as u64);
        Ok(json!({"ok":true,"sessionId":id,"bytesRead":count,"dataBase64":STANDARD.encode(bytes)}))
    }

    fn write(&mut self, id: &str, input: &[u8]) -> Result<Value, &'static str> {
        if input.is_empty() || input.len() > MAX_INPUT {
            return Err(INVALID);
        }
        let session = self.owned(id)?;
        let written = session.writer.write(input).map_err(|_| IO)?;
        session.bytes_sent = session.bytes_sent.saturating_add(written as u64);
        Ok(json!({"ok":true,"sessionId":id,"bytesWritten":written}))
    }

    fn resize(&mut self, id: &str, cols: u16, rows: u16) -> Result<Value, &'static str> {
        if !(20..=300).contains(&cols) || !(5..=100).contains(&rows) {
            return Err(INVALID);
        }
        self.owned(id)?
            .master
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|_| IO)?;
        Ok(json!({"ok":true,"cols":cols,"rows":rows}))
    }

    fn close(&mut self, id: &str) -> Result<Value, &'static str> {
        self.owned(id)?;
        self.entries.remove(id);
        Ok(json!({"ok":true,"closed":true}))
    }
}

fn valid_host(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 || host.starts_with('-') {
        return false;
    }
    if host.parse::<IpAddr>().is_ok() {
        return true;
    }
    host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && label.starts_with(|c: char| c.is_ascii_alphanumeric())
            && label.ends_with(|c: char| c.is_ascii_alphanumeric())
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}
fn valid_user(user: &str) -> bool {
    !user.is_empty()
        && user.len() <= 64
        && !user.starts_with('-')
        && user
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}
fn only(args: &Map<String, Value>, keys: &[&str]) -> Result<(), &'static str> {
    if args.keys().all(|k| keys.contains(&k.as_str())) {
        Ok(())
    } else {
        Err(INVALID)
    }
}
fn text<'a>(args: &'a Map<String, Value>, key: &str) -> Result<&'a str, &'static str> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .ok_or(INVALID)
}
fn number(args: &Map<String, Value>, key: &str, default: u64) -> Result<u64, &'static str> {
    args.get(key)
        .map_or(Ok(default), |v| v.as_u64().ok_or(INVALID))
}
pub fn enabled(cfg: &Value) -> bool {
    cfg["deviceAccess"]["ssh"]["enabled"] == true
}

pub fn tool() -> Value {
    json!({"name":NAME,
    "description":"Projectless OpenSSH with approved hosts and OS-managed key authentication. Host-key trust is strict; no password prompts, raw transcripts or session content are persisted.",
    "inputSchema":{"type":"object","required":["action"],"additionalProperties":false,
        "properties":{
            "action":{"type":"string","enum":["open","status","read","write","resize","close"]},
            "host":{"type":"string","minLength":1,"maxLength":253},
            "user":{"type":"string","minLength":1,"maxLength":64},
            "port":{"type":"integer","minimum":1,"maximum":65535},
            "cols":{"type":"integer","minimum":20,"maximum":300},
            "rows":{"type":"integer","minimum":5,"maximum":100},
            "sessionId":{"type":"string","minLength":36,"maxLength":36},
            "maxBytes":{"type":"integer","minimum":1,"maximum":32768},
            "waitMs":{"type":"integer","minimum":0,"maximum":2000},
            "dataBase64":{"type":"string","maxLength":5472}
        }}})
}

pub fn call(
    sessions: &mut Sessions,
    cfg: &Value,
    args: &Map<String, Value>,
) -> Result<Value, &'static str> {
    if !enabled(cfg) {
        return Err(DENIED);
    }
    match text(args, "action")? {
        "open" => {
            only(args, &["action", "host", "user", "port", "cols", "rows"])?;
            let port = u16::try_from(number(args, "port", 22)?).map_err(|_| INVALID)?;
            let cols = u16::try_from(number(args, "cols", 80)?).map_err(|_| INVALID)?;
            let rows = u16::try_from(number(args, "rows", 24)?).map_err(|_| INVALID)?;
            sessions.open(
                &cfg["deviceAccess"]["ssh"],
                text(args, "host")?,
                text(args, "user")?,
                port,
                cols,
                rows,
            )
        }
        "status" => {
            only(args, &["action", "sessionId"])?;
            sessions.status(text(args, "sessionId")?)
        }
        "read" => {
            only(args, &["action", "sessionId", "maxBytes", "waitMs"])?;
            let limit = usize::try_from(number(args, "maxBytes", 4096)?).map_err(|_| INVALID)?;
            sessions.read(text(args, "sessionId")?, limit, number(args, "waitMs", 0)?)
        }
        "write" => {
            only(args, &["action", "sessionId", "dataBase64"])?;
            if cfg["deviceAccess"]["ssh"]["allowInput"] != true {
                return Err(DENIED);
            }
            let encoded = text(args, "dataBase64")?;
            if encoded.len() > 5472 {
                return Err(INVALID);
            }
            let bytes = STANDARD.decode(encoded).map_err(|_| INVALID)?;
            sessions.write(text(args, "sessionId")?, &bytes)
        }
        "resize" => {
            only(args, &["action", "sessionId", "cols", "rows"])?;
            let cols = u16::try_from(number(args, "cols", 80)?).map_err(|_| INVALID)?;
            let rows = u16::try_from(number(args, "rows", 24)?).map_err(|_| INVALID)?;
            sessions.resize(text(args, "sessionId")?, cols, rows)
        }
        "close" => {
            only(args, &["action", "sessionId"])?;
            sessions.close(text(args, "sessionId")?)
        }
        _ => Err(INVALID),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_shell_spawn_without_exact_local_approval() {
        let mut sessions = Sessions::default();
        let off = json!({"deviceAccess":{"ssh":{"enabled":false}}});
        let request = json!({"action":"open","host":"router.local","user":"root"});
        assert_eq!(
            call(&mut sessions, &off, request.as_object().unwrap()),
            Err(DENIED)
        );
        let on = json!({"deviceAccess":{"ssh":{"enabled":true,"approvedHosts":[],"executable":"C:/missing/ssh.exe"}}});
        assert_eq!(
            call(&mut sessions, &on, request.as_object().unwrap()),
            Err(DENIED)
        );
        assert!(sessions.entries.is_empty());
    }
    #[test]
    fn hostile_hosts_and_usernames_cannot_become_ssh_flags() {
        assert!(!valid_host("-oProxyCommand=bad"));
        assert!(!valid_host("router host"));
        assert!(!valid_user("-F"));
        assert!(valid_host("192.168.1.1"));
        assert!(valid_host("router.local"));
        assert!(valid_user("admin"));
    }
}
