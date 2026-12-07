//! P22 owner-local, one approved current Git review, separate from Write/Read.
#![cfg(target_os = "linux")]

use relai_managed_custody::offer;
use serde_json::{Value, json};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

const SCHEMA: &str = "relai-owner-one-file-review-v1";
const STAGED_SCHEMA: &str = "relai-owner-one-file-staged-review-v1";
const MAX_REVIEW_BYTES: u32 = 16384;

fn current_parent() -> libc::pid_t {
    // SAFETY: no arguments; reads only this process's current parent ID.
    unsafe { libc::getppid() }
}
const FIELDS: &[&str] = &[
    "schema",
    "workspace",
    "relPath",
    "indexSha256",
    "indexedBlobSha1",
    "baseSha256",
    "currentSha256",
    "branch",
    "commitOid",
    "treeOid",
    "maxBytes",
];

const STAGED_FIELDS: &[&str] = &[
    "schema",
    "workspace",
    "relPath",
    "indexSha256",
    "indexedBlobSha1",
    "headBlobSha1",
    "headSha256",
    "indexedSha256",
    "branch",
    "commitOid",
    "treeOid",
    "maxBytes",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Unavailable;

fn hex<const N: usize>(s: &str) -> Result<[u8; N], Unavailable> {
    if s.len() != N * 2
        || !s
            .bytes()
            .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
    {
        return Err(Unavailable);
    }
    let nib = |v: u8| {
        if v.is_ascii_digit() {
            v - b'0'
        } else {
            v - b'a' + 10
        }
    };
    let mut result = [0; N];
    for (i, p) in s.as_bytes().chunks_exact(2).enumerate() {
        result[i] = nib(p[0]) * 16 + nib(p[1]);
    }
    Ok(result)
}

/// Non-Serde type: created only by the verified local direct-parent channel,
/// not from MCP, the tagged config, a read grant, or the review projector.
pub(crate) struct IssuedReview {
    workspace: String,
    rel_path: String,
    pub(crate) index: [u8; 32],
    pub(crate) indexed_blob: [u8; 20],
    // Presence is derived only from the separate canonical staged owner envelope.
    // In that case base/current pin HEAD/index, not index/live.
    pub(crate) staged_head_blob: Option<[u8; 20]>,
    pub(crate) base: [u8; 32],
    pub(crate) current: [u8; 32],
    pub(crate) branch: String,
    pub(crate) commit_oid: [u8; 20],
    pub(crate) tree_oid: [u8; 20],
    max_bytes: u32,
}

fn parse_owner(body: &[u8]) -> Result<IssuedReview, Unavailable> {
    let v: Value = serde_json::from_slice(body).map_err(|_| Unavailable)?;
    if serde_json::to_vec(&v).map_err(|_| Unavailable)? != body {
        return Err(Unavailable);
    }
    let obj = v.as_object().ok_or(Unavailable)?;
    let get = |s: &str| obj.get(s).and_then(Value::as_str).ok_or(Unavailable);
    let (staged, fields) = match get("schema")? {
        SCHEMA => (false, FIELDS),
        STAGED_SCHEMA => (true, STAGED_FIELDS),
        _ => return Err(Unavailable),
    };
    if fields.len() != obj.len() || !fields.iter().all(|k| obj.contains_key(*k)) {
        return Err(Unavailable);
    }
    let alias = get("workspace")?;
    let path = get("relPath")?;
    if alias.is_empty()
        || alias.len() > 64
        || !alias
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(Unavailable);
    }
    if path.len() > 120
        || !path
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        || !path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        || !(path.ends_with(".md") || path.ends_with(".txt"))
        || !crate::released_read::ordinary(path)
    {
        return Err(Unavailable);
    }
    let max = obj["maxBytes"]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .ok_or(Unavailable)?;
    if !(1000..=MAX_REVIEW_BYTES).contains(&max) {
        return Err(Unavailable);
    }
    let branch = get("branch")?;
    if branch.is_empty()
        || branch.len() > 64
        || !branch.as_bytes()[0].is_ascii_alphanumeric()
        || !branch
            .bytes()
            .all(|v| v.is_ascii_alphanumeric() || matches!(v, b'-' | b'_'))
    {
        return Err(Unavailable);
    }
    let proof = IssuedReview {
        workspace: alias.into(),
        rel_path: path.into(),
        index: hex(get("indexSha256")?)?,
        indexed_blob: hex(get("indexedBlobSha1")?)?,
        staged_head_blob: if staged {
            Some(hex(get("headBlobSha1")?)?)
        } else {
            None
        },
        base: hex(get(if staged { "headSha256" } else { "baseSha256" })?)?,
        current: hex(get(if staged {
            "indexedSha256"
        } else {
            "currentSha256"
        })?)?,
        branch: branch.into(),
        commit_oid: hex(get("commitOid")?)?,
        tree_oid: hex(get("treeOid")?)?,
        max_bytes: max,
    };
    // Equality of the two pin digests is legitimate after an independently
    // reviewed inverse (and emptiness of exact diff still must be proved).
    if let Some(head) = proof.staged_head_blob {
        if head == proof.indexed_blob || proof.base == proof.current {
            return Err(Unavailable);
        }
    }
    Ok(proof)
}

pub(crate) fn from_owner(peer: UnixStream) -> Result<ReviewConnection, Unavailable> {
    let parent = current_parent();
    if parent <= 1 {
        return Err(Unavailable);
    }
    let b = offer::consume_verified_owner_envelope(peer).map_err(|_| Unavailable)?;
    if current_parent() != parent {
        return Err(Unavailable);
    }
    let claim = parse_owner(b.as_bytes())?;
    Ok(ReviewConnection {
        claim,
        spent: false,
        deadline: Instant::now() + Duration::from_secs(90),
        parent,
    })
}

pub(crate) struct ReviewConnection {
    claim: IssuedReview,
    spent: bool,
    deadline: Instant,
    parent: libc::pid_t,
}
pub(crate) struct ApprovedRead<'a> {
    pub(crate) claim: &'a IssuedReview,
    pub(crate) bytes: u32,
    expires: Instant,
    parent: libc::pid_t,
}
impl ApprovedRead<'_> {
    pub(crate) fn still_in_review_window(&self) -> bool {
        Instant::now() < self.expires && current_parent() == self.parent
    }
}

impl IssuedReview {
    pub(crate) fn workspace(&self) -> &str {
        &self.workspace
    }
    pub(crate) fn path(&self) -> &str {
        &self.rel_path
    }
}
impl ReviewConnection {
    pub(crate) fn active(&self) -> bool {
        !self.spent && Instant::now() < self.deadline && current_parent() == self.parent
    }
    /// Startup root/index admission uses only the already issued exact pins.
    /// This accessor is not permission to read either file body before take().
    pub(crate) fn claim_for_attachment(&self) -> Option<&IssuedReview> {
        self.active().then_some(&self.claim)
    }

    pub(crate) fn tool(&self) -> Option<Value> {
        let staged = self.claim.staged_head_blob.is_some();
        self.active().then(||json!({
         "name":"relai_changes","title":"Review One Git-Tracked File",
         "description":if staged {
            "Read the independently approved staged version against the selected HEAD. No staging or other changes."
          } else {
            "Read one independently approved current unstaged diff against the held Git index. No staging, restore, command, validation or broader access."
          },
         "inputSchema":{"type":"object","additionalProperties":false,
           "required":["action","workspace","path","scope","staged"],
           "properties":{
            "action":{"const":"diff"},"workspace":{"type":"string"},"path":{"type":"string"},
            "scope":{"const":"workspace"},"staged":{"const":staged},
            "maxBytes":{"type":"integer","minimum":1000,"maximum":MAX_REVIEW_BYTES},
            "redactSensitive":{"const":false}
           }},
         "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}
        }))
    }
    /// Spend admission before asking the only allowed FD reader to read the
    /// selected versions. Bad routes or malformed arguments cannot spend or
    /// broaden authority. No leaf bytes or statuses are returned here.
    pub(crate) fn take(&mut self, args: &Value) -> Result<ApprovedRead<'_>, Unavailable> {
        let o = args.as_object().ok_or(Unavailable)?;
        if !self.active()
            || !o.keys().all(|k| {
                matches!(
                    k.as_str(),
                    "action"
                        | "workspace"
                        | "path"
                        | "scope"
                        | "staged"
                        | "maxBytes"
                        | "redactSensitive"
                )
            })
            || args["action"] != "diff"
            || args["scope"] != "workspace"
            || args["staged"].as_bool() != Some(self.claim.staged_head_blob.is_some())
            || args["workspace"].as_str() != Some(self.claim.workspace())
            || args["path"].as_str() != Some(self.claim.path())
            || o.get("redactSensitive").is_some_and(|x| x != false)
        {
            return Err(Unavailable);
        }
        let max = match o.get("maxBytes") {
            Some(v) => v
                .as_u64()
                .and_then(|x| u32::try_from(x).ok())
                .ok_or(Unavailable)?,
            None => self.claim.max_bytes,
        };
        if !(1000..=self.claim.max_bytes).contains(&max) {
            return Err(Unavailable);
        }
        self.spent = true;
        Ok(ApprovedRead {
            claim: &self.claim,
            bytes: max,
            expires: self.deadline,
            parent: self.parent,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant() -> Value {
        json!({
          "schema":SCHEMA,"workspace":"demo","relPath":"checklist.txt","indexSha256":"c".repeat(64),
          "indexedBlobSha1":"d".repeat(40),"baseSha256":"a".repeat(64),"currentSha256":"b".repeat(64),
          "branch":"main","commitOid":"e".repeat(40),"treeOid":"f".repeat(40),"maxBytes":1024
        })
    }
    fn request() -> Value {
        json!({"action":"diff","workspace":"demo","path":"checklist.txt","scope":"workspace","staged":false,"maxBytes":1024})
    }
    fn conn(v: Value) -> ReviewConnection {
        ReviewConnection {
            claim: parse_owner(&serde_json::to_vec(&v).unwrap()).ok().unwrap(),
            spent: false,
            deadline: Instant::now() + Duration::from_secs(60),
            parent: current_parent(),
        }
    }

    #[test]
    fn wrong_route_does_not_spend_and_one_exact_call_consumes() {
        let mut c = conn(grant());
        assert!(c.tool().is_some());
        for (key, rejected) in [
            ("path", json!("sibling.txt")),
            ("scope", json!("task")),
            ("staged", json!(true)),
            ("action", json!("restore")),
            ("maxBytes", json!(1025)),
            ("workspace", json!("other")),
            ("redactSensitive", json!(true)),
            ("work_id", json!("new")),
        ] {
            let mut rq = request();
            rq[key] = rejected;
            assert!(c.take(&rq).is_err(), "{key}");
            assert!(c.active());
        }
        let response = c.take(&request()).ok().unwrap();
        assert_eq!(response.claim.path(), "checklist.txt");
        assert_eq!(response.claim.current, [0xbb; 32]);
        assert_eq!(response.bytes, 1024);
        assert!(!c.active() && c.tool().is_none());
        assert!(c.take(&request()).is_err());
    }
    #[test]
    fn staged_claim_is_distinct_and_never_upgrades_current_owner_claim() {
        let mut staged = grant();
        staged["schema"] = json!(STAGED_SCHEMA);
        assert!(parse_owner(&serde_json::to_vec(&staged).unwrap()).is_err());
        let fields = staged.as_object_mut().unwrap();
        fields.remove("baseSha256");
        fields.remove("currentSha256");
        staged["headBlobSha1"] = json!("6".repeat(40));
        staged["headSha256"] = json!("7".repeat(64));
        staged["indexedSha256"] = json!("8".repeat(64));
        let mut c = conn(staged.clone());
        assert_eq!(
            c.tool().unwrap()["inputSchema"]["properties"]["staged"]["const"],
            true
        );
        assert!(c.take(&request()).is_err() && c.active());
        let mut rq = request();
        rq["staged"] = json!(true);
        let response = c.take(&rq).ok().unwrap();
        assert_eq!(response.claim.staged_head_blob, Some([0x66; 20]));
        assert_eq!(response.claim.base, [0x77; 32]);
        assert_eq!(response.claim.current, [0x88; 32]);
        assert!(!c.active());
        let mut old = conn(grant());
        assert!(old.take(&rq).is_err() && old.active());
        staged["headBlobSha1"] = staged["indexedBlobSha1"].clone();
        assert!(parse_owner(&serde_json::to_vec(&staged).unwrap()).is_err());
    }

    #[test]
    fn canonical_clean_and_review_expiry() {
        let mut v = grant();
        v["currentSha256"] = v["baseSha256"].clone();
        let mut c = conn(v.clone());
        assert_eq!(c.claim.base, c.claim.current);
        c.deadline = Instant::now();
        assert!(c.take(&request()).is_err() && c.tool().is_none());
        let mut noncanonical = serde_json::to_vec(&v).unwrap();
        noncanonical.push(b' ');
        assert!(parse_owner(&noncanonical).is_err());
        let mut duplicate = br#"{"schema":"relai-owner-one-file-review-v1","#.to_vec();
        duplicate.extend_from_slice(&serde_json::to_vec(&v).unwrap()[1..]);
        assert!(parse_owner(&duplicate).is_err());
        v["relPath"] = json!("../checklist.txt");
        assert!(parse_owner(&serde_json::to_vec(&v).unwrap()).is_err());
    }
}
