//! P23 exact INDEX -> existing worktree leaf owner approval.
//! Separate private startup-domain from edit, diff, and ordinary MCP reads.
#![cfg(target_os = "linux")]

use relai_managed_custody::offer;
use serde_json::{Value, json};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

const SCHEMA: &str = "relai-owner-one-file-index-restore-v1";
const FIELDS: &[&str] = &[
    "schema",
    "workspace",
    "relPath",
    "indexSha256",
    "indexedBlobSha1",
    "indexedContentSha256",
    "currentContentSha256",
    "currentInode",
    "currentDevice",
];
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Denied;
type R<T> = Result<T, Denied>;

fn parent() -> libc::pid_t {
    // SAFETY: no args and read-only kernel identity of current process.
    unsafe { libc::getppid() }
}
fn hex<const N: usize>(s: &str) -> R<[u8; N]> {
    if s.len() != N * 2
        || !s
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    {
        return Err(Denied);
    }
    let num = |b: u8| {
        if b.is_ascii_digit() {
            b - b'0'
        } else {
            b - b'a' + 10
        }
    };
    let mut o = [0; N];
    for (pos, pair) in s.as_bytes().chunks_exact(2).enumerate() {
        o[pos] = num(pair[0]) * 16 + num(pair[1]);
    }
    Ok(o)
}

pub(crate) struct IssuedRestore {
    pub(crate) workspace: String,
    pub(crate) leaf: String,
    pub(crate) index: [u8; 32],
    pub(crate) indexed_oid: [u8; 20],
    pub(crate) indexed_body: [u8; 32],
    pub(crate) original_body: [u8; 32],
    pub(crate) original_inode: u64,
    pub(crate) original_device: u64,
}

fn parse(body: &[u8]) -> R<IssuedRestore> {
    let v: Value = serde_json::from_slice(body).map_err(|_| Denied)?;
    if serde_json::to_vec(&v).map_err(|_| Denied)? != body {
        return Err(Denied);
    }
    let o = v.as_object().ok_or(Denied)?;
    if o.len() != FIELDS.len() || !FIELDS.iter().all(|x| o.contains_key(*x)) {
        return Err(Denied);
    }
    let get = |k: &str| o.get(k).and_then(Value::as_str).ok_or(Denied);
    if get("schema")? != SCHEMA {
        return Err(Denied);
    }
    let workspace = get("workspace")?;
    let leaf = get("relPath")?;
    if workspace.len() > 64
        || !workspace
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        || !workspace
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        || leaf.len() > 120
        || !leaf
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        || !leaf
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        || !(leaf.ends_with(".md") || leaf.ends_with(".txt"))
        || !crate::released_read::ordinary(leaf)
    {
        return Err(Denied);
    }
    // Decimal strings preserve full native widths over Node/JSON, and are
    // independently obtained from the current named file (not a wire hint).
    let number = |s: &str| -> R<u64> {
        let v: u64 = s.parse().map_err(|_| Denied)?;
        if v == 0 || v.to_string() != s {
            return Err(Denied);
        }
        Ok(v)
    };
    Ok(IssuedRestore {
        workspace: workspace.into(),
        leaf: leaf.into(),
        index: hex(get("indexSha256")?)?,
        indexed_oid: hex(get("indexedBlobSha1")?)?,
        indexed_body: hex(get("indexedContentSha256")?)?,
        original_body: hex(get("currentContentSha256")?)?,
        original_inode: number(get("currentInode")?)?,
        original_device: number(get("currentDevice")?)?,
    })
}

pub(crate) struct RestoreConnection {
    claim: IssuedRestore,
    spent: bool,
    holder: libc::pid_t,
    expires: Instant,
}
pub(crate) struct ApprovedRestore<'a> {
    pub(crate) claim: &'a IssuedRestore,
    pub(crate) preview: bool,
    holder: libc::pid_t,
    expires: Instant,
}
impl ApprovedRestore<'_> {
    pub(crate) fn still_authorized(&self) -> bool {
        parent() == self.holder && Instant::now() < self.expires
    }
}
pub(crate) fn adopt(peer: UnixStream) -> R<RestoreConnection> {
    let holder = parent();
    if holder <= 1 {
        return Err(Denied);
    }
    let claim = parse(offer::consume_verified_owner_envelope(peer).map_err(|_| Denied)?.as_bytes())?;
    if parent() != holder {
        return Err(Denied);
    }
    Ok(RestoreConnection {
        claim,
        spent: false,
        holder,
        expires: Instant::now() + Duration::from_secs(90),
    })
}
impl RestoreConnection {
    pub(crate) fn offer(&self) -> Option<&IssuedRestore> {
        (!self.spent && parent() == self.holder && Instant::now() < self.expires)
            .then_some(&self.claim)
    }
    pub(crate) fn tool(&self) -> Option<Value> {
        self.offer().map(|_|json!({"name":"relai_changes","title":"Restore One Git-Tracked File from the Index",
           "description":"Restore one separately approved existing file to the verified Git index. No staging, HEAD restore, commands or untracked removal.",
           "inputSchema":{"type":"object","additionalProperties":false,
              "required":["action","workspace","paths"],"properties":{
                "action":{"const":"restore"},"workspace":{"type":"string"},
                "paths":{"type":"array","minItems":1,"maxItems":1,"items":{"type":"string"}},
                "dryRun":{"type":"boolean"}
              }},
           "annotations":{"readOnlyHint":false,"destructiveHint":true,"openWorldHint":false}
        }))
    }
    /// Accepted Git-shaped calls are apply by default under independent
    /// authority; dryRun:true is an explicitly private planning extension.
    /// Wrong shapes do not spend issuance; the one admitted apply spends it
    /// before any write, including a verified no-op or an unknown result.
    pub(crate) fn take(&mut self, args: &Value) -> R<ApprovedRestore<'_>> {
        if self.offer().is_none() {
            return Err(Denied);
        }
        let o = args.as_object().ok_or(Denied)?;
        if !o
            .keys()
            .all(|x| matches!(x.as_str(), "action" | "workspace" | "paths" | "dryRun"))
            || args["action"] != "restore"
            || args["workspace"].as_str() != Some(&self.claim.workspace)
            || !args["paths"]
                .as_array()
                .is_some_and(|a| a.len() == 1 && a[0].as_str() == Some(&self.claim.leaf))
        {
            return Err(Denied);
        }
        let preview = match o.get("dryRun") {
            Some(Value::Bool(x)) => *x,
            None => false,
            _ => return Err(Denied),
        };
        if !preview {
            self.spent = true;
        }
        Ok(ApprovedRestore {
            claim: &self.claim,
            preview,
            holder: self.holder,
            expires: self.expires,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn canonical() -> Value {
        json!({"schema":SCHEMA,"workspace":"demo","relPath":"checklist.txt","indexSha256":"c".repeat(64),
          "indexedBlobSha1":"d".repeat(40),"indexedContentSha256":"b".repeat(64),"currentContentSha256":"a".repeat(64),
          "currentInode":"102","currentDevice":"39"})
    }
    fn connection() -> RestoreConnection {
        let bytes = serde_json::to_vec(&canonical()).unwrap();
        RestoreConnection {
            claim: parse(&bytes).ok().unwrap(),
            spent: false,
            holder: parent(),
            expires: Instant::now() + Duration::from_secs(60),
        }
    }
    fn request() -> Value {
        json!({"action":"restore","workspace":"demo","paths":["checklist.txt"]})
    }
    #[test]
    fn exact_git_default_is_single_use_preview_does_not_spend() {
        let mut c = connection();
        let mut preview = request();
        preview["dryRun"] = json!(true);
        assert!(c.take(&preview).ok().unwrap().preview && c.offer().is_some());
        assert!(!c.take(&request()).ok().unwrap().preview);
        assert!(c.take(&request()).is_err() && c.tool().is_none());
    }
    #[test]
    fn guarded_shapes_do_not_spend() {
        let mut c = connection();
        for (k, v) in [
            ("action", json!("diff")),
            ("paths", json!(["checklist.txt", "sibling.md"])),
            ("paths", json!(["./checklist.txt"])),
            ("paths", json!([":(literal)checklist.txt"])),
            ("workspace", json!("other")),
            ("staged", json!(true)),
            ("expectedSha256", json!("0".repeat(64))),
            ("dryRun", json!("false")),
            ("work_id", json!("foreign")),
        ] {
            let mut v2 = request();
            v2[k] = v;
            assert!(c.take(&v2).is_err(), "{k}");
        }
        assert!(c.offer().is_some());
    }
    #[test]
    fn untrusted_identity_repr_and_expired_hold_rejected() {
        let mut body = canonical();
        body["currentInode"] = json!("0102");
        assert!(parse(&serde_json::to_vec(&body).unwrap()).is_err());
        body["currentInode"] = json!(102);
        assert!(parse(&serde_json::to_vec(&body).unwrap()).is_err());
        let mut b = serde_json::to_vec(&canonical()).unwrap();
        b.push(b'\n');
        assert!(parse(&b).is_err());
        let mut c = connection();
        c.expires = Instant::now();
        assert!(c.take(&request()).is_err());
    }
}
